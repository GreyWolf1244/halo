//! Downloads against a local HTTP server that misbehaves the way real
//! connections do near the end of a big file: it goes silent mid-file, goes
//! silent a few bytes before the end, never answers, or fails without
//! progress. Every case must end in a finished model or a clear error, never
//! a hang. (v0.2.1: "the model download gets stuck at the end".)

use halo_dl::{extracting_path, fetch, is_ready, part_path, Job, Kind, Opts, Phase, Tick, CORRUPT, PAUSED};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the server does with one request.
#[derive(Clone, Copy, Debug)]
enum Act {
    /// Send everything asked for.
    Full,
    /// Send headers, then bytes up to this absolute offset, then go silent.
    StallAt(u64),
    /// Accept the connection and never answer.
    Silent,
    /// Answer 500.
    Fail,
    /// Send this many more bytes than the request's start, then go silent.
    StallAfter(u64),
    /// No Content-Length (stream until close); a ranged request gets a bare 416.
    NoLength,
}

struct Server {
    url: String,
    hits: Arc<AtomicUsize>,
    ranges: Arc<Mutex<Vec<u64>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn serve(body: Vec<u8>, script: Vec<Act>, then: Act) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/models/test-model.tar.bz2", l.local_addr().unwrap());
    let body = Arc::new(body);
    let hits = Arc::new(AtomicUsize::new(0));
    let ranges = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let (h, r, s) = (hits.clone(), ranges.clone(), stop.clone());
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(c) = c else { continue };
            let i = h.fetch_add(1, Ordering::SeqCst);
            let act = script.get(i).copied().unwrap_or(then);
            let (body, r, s) = (body.clone(), r.clone(), s.clone());
            std::thread::spawn(move || handle(c, &body, act, &r, &s));
        }
    });
    Server { url, hits, ranges, stop }
}

fn handle(mut c: TcpStream, body: &[u8], act: Act, ranges: &Mutex<Vec<u64>>, stop: &AtomicBool) {
    let mut req = Vec::new();
    let mut b = [0u8; 1];
    while !req.ends_with(b"\r\n\r\n") {
        if c.read(&mut b).unwrap_or(0) == 0 {
            return;
        }
        req.push(b[0]);
    }
    let req = String::from_utf8_lossy(&req).to_ascii_lowercase();
    let start: u64 = req.lines().find_map(|l| l.strip_prefix("range: bytes=")).and_then(|v| v.trim().trim_end_matches('-').parse().ok()).unwrap_or(0);
    ranges.lock().unwrap().push(start);
    let hold = |stop: &AtomicBool| {
        let t = Instant::now();
        while !stop.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let total = body.len() as u64;
    match act {
        Act::Silent => return hold(stop),
        Act::Fail => {
            let _ = c.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return;
        }
        Act::NoLength => {
            if start > 0 {
                let _ = c.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            } else {
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                let _ = c.write_all(body);
            }
            return;
        }
        _ => {}
    }
    let head = if start > 0 {
        format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n", total - start, start, total - 1, total)
    } else {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n")
    };
    if c.write_all(head.as_bytes()).is_err() {
        return;
    }
    let end = match act {
        Act::StallAt(at) => at.max(start).min(total),
        Act::StallAfter(n) => (start + n).min(total),
        _ => total,
    };
    for chunk in body[start as usize..end as usize].chunks(64 * 1024) {
        if c.write_all(chunk).is_err() {
            return;
        }
    }
    let _ = c.flush();
    if end < total {
        hold(stop);
    }
}

/// Deterministic, poorly compressible bytes (like model weights).
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

const NEED: [&str; 4] = ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"];

/// A tar.bz2 shaped like the Parakeet archive: one top-level folder with the
/// model files, plus test_wavs/ and a README that are skipped.
fn archive() -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let files: Vec<(String, Vec<u8>)> = vec![
        ("encoder.int8.onnx".into(), noise(3_000_000, 1)),
        ("decoder.int8.onnx".into(), noise(700_000, 2)),
        ("joiner.int8.onnx".into(), noise(400_000, 3)),
        ("tokens.txt".into(), b"<blk> 0\nhello 1\n".to_vec()),
    ];
    let mut tar = tar::Builder::new(Vec::new());
    let mut add = |path: &str, data: &[u8]| {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, path, data).unwrap();
    };
    for (n, d) in &files {
        add(&format!("sherpa-test-model/{n}"), d);
    }
    add("sherpa-test-model/README.md", b"readme");
    add("sherpa-test-model/test_wavs/0.wav", &noise(1000, 4));
    let raw = tar.into_inner().unwrap();
    let mut bz = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
    bz.write_all(&raw).unwrap();
    (bz.finish().unwrap(), files)
}

fn sha(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("halo-dl-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn opts() -> Opts {
    Opts {
        stall: Duration::from_millis(1500),
        max_attempts: 4,
        backoff: Duration::from_millis(100),
        backoff_max: Duration::from_millis(400),
        tick: Duration::ZERO,
        no_proxy: true,
        ..Opts::default()
    }
}

/// Run `fetch` on its own thread with a hard limit, so a regression fails
/// the test instead of hanging CI.
fn run(job_url: String, sha: String, size: u64, kind: Kind, dest: PathBuf, cancel: Arc<AtomicBool>, o: Opts, limit: Duration) -> (Result<(), String>, Vec<Tick>, Duration) {
    let (tx, rx) = std::sync::mpsc::channel();
    let t0 = Instant::now();
    std::thread::spawn(move || {
        let mut ticks = Vec::new();
        let job = Job { url: &job_url, sha256: &sha, size, kind, dest: &dest, need: &NEED };
        let r = fetch(&job, &cancel, &o, &mut |t| ticks.push(t));
        let _ = tx.send((r, ticks));
    });
    let (r, ticks) = rx.recv_timeout(limit).expect("fetch hung");
    (r, ticks, t0.elapsed())
}

fn check_unpacked(dest: &PathBuf, files: &[(String, Vec<u8>)]) {
    for (n, d) in files {
        assert_eq!(&std::fs::read(dest.join(n)).unwrap(), d, "{n}");
    }
    assert!(!dest.join("README.md").exists());
    assert!(!dest.join("test_wavs").exists());
}

#[test]
fn stalls_mid_file_and_at_the_last_bytes_then_finishes_with_extract_progress() {
    let (body, files) = archive();
    let n = body.len() as u64;
    // 1: silent mid-file, 2: never answers, 3: silent 7 bytes before the end, 4: the rest.
    let srv = serve(body.clone(), vec![Act::StallAt(n * 2 / 5), Act::Silent, Act::StallAt(n - 7), Act::Full], Act::Full);
    let dir = tmpdir("stall");
    let dest = dir.join("parakeet");
    let (r, ticks, took) = run(srv.url.clone(), sha(&body), n, Kind::TarBz2, dest.clone(), Arc::new(AtomicBool::new(false)), opts(), Duration::from_secs(60));
    r.expect("download finishes after stalls");
    assert!(took < Duration::from_secs(30), "took {took:?}");
    assert_eq!(srv.hits.load(Ordering::SeqCst), 4);
    let ranges = srv.ranges.lock().unwrap().clone();
    assert_eq!(ranges[0], 0);
    assert_eq!(ranges[2], n * 2 / 5, "resumed where the first stall left off");
    assert_eq!(ranges[3], n - 7, "resumed 7 bytes before the end");
    check_unpacked(&dest, &files);
    let job = Job { url: &srv.url, sha256: "", size: n, kind: Kind::TarBz2, dest: &dest, need: &NEED };
    assert!(is_ready(&job));
    assert!(!part_path(&dest, &srv.url).exists(), "the .part is removed");
    assert!(!extracting_path(&dest).exists(), "no .extracting left behind");

    // Download progress reaches the full size.
    let dl: Vec<u64> = ticks.iter().filter(|t| t.phase == Phase::Download).map(|t| t.done).collect();
    assert_eq!(*dl.iter().max().unwrap(), n);
    // Extract progress: non-zero, never going back, ending at the archive size.
    let ex: Vec<u64> = ticks.iter().filter(|t| t.phase == Phase::Extract).map(|t| t.done).collect();
    assert!(ex.iter().filter(|&&d| d > 0).count() >= 3, "extract reports progress: {ex:?}");
    assert!(ex.windows(2).all(|w| w[1] >= w[0]), "extract progress never goes back");
    let distinct: std::collections::BTreeSet<u64> = ex.iter().copied().collect();
    assert!(distinct.len() >= 3, "extract progress moves");
    assert_eq!(*ex.last().unwrap(), n);
    assert!(ticks.iter().all(|t| t.total == n));
}

#[test]
fn pause_works_while_a_read_is_stuck_and_resume_continues_after_a_restart() {
    let (body, files) = archive();
    let n = body.len() as u64;
    let half = n / 2;
    let srv = serve(body.clone(), vec![Act::StallAt(half)], Act::Full);
    let dir = tmpdir("pause");
    let dest = dir.join("parakeet");
    let cancel = Arc::new(AtomicBool::new(false));
    let mut o = opts();
    o.stall = Duration::from_secs(40); // the watchdog alone would wait 40 s
    {
        let c = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            c.store(true, Ordering::SeqCst);
        });
    }
    let (r, _, took) = run(srv.url.clone(), sha(&body), n, Kind::TarBz2, dest.clone(), cancel.clone(), o, Duration::from_secs(20));
    assert_eq!(r.unwrap_err(), PAUSED);
    assert!(took < Duration::from_secs(4), "pause answered in {took:?}");
    let kept = std::fs::metadata(part_path(&dest, &srv.url)).unwrap().len();
    assert!(kept > 0 && kept <= half, "what arrived is kept ({kept} of {half})");

    // Like quitting and opening Halo again: a fresh call picks up from the .part.
    cancel.store(false, Ordering::SeqCst);
    let (r, _, _) = run(srv.url.clone(), sha(&body), n, Kind::TarBz2, dest.clone(), cancel, opts(), Duration::from_secs(30));
    r.expect("resume finishes");
    assert_eq!(srv.ranges.lock().unwrap()[1], kept, "resumed from the .part");
    check_unpacked(&dest, &files);
}

#[test]
fn every_attempt_with_progress_resets_the_attempt_count() {
    let (body, files) = archive();
    let n = body.len() as u64;
    // 10 stalls in a row (more than max_attempts = 4), each after new bytes.
    let srv = serve(body.clone(), vec![Act::StallAfter(n / 12); 10], Act::Full);
    let dir = tmpdir("reset");
    let dest = dir.join("parakeet");
    let mut o = opts();
    o.stall = Duration::from_millis(400);
    let (r, _, _) = run(srv.url.clone(), sha(&body), n, Kind::TarBz2, dest.clone(), Arc::new(AtomicBool::new(false)), o, Duration::from_secs(60));
    r.expect("finishes despite many stalls");
    assert_eq!(srv.hits.load(Ordering::SeqCst), 11);
    check_unpacked(&dest, &files);
}

#[test]
fn a_server_that_keeps_failing_ends_in_an_error_not_a_spinner() {
    let (body, _) = archive();
    let n = body.len() as u64;
    let srv = serve(body.clone(), vec![], Act::Fail);
    let dir = tmpdir("fail");
    let (r, _, took) = run(srv.url.clone(), sha(&body), n, Kind::TarBz2, dir.join("parakeet"), Arc::new(AtomicBool::new(false)), opts(), Duration::from_secs(20));
    let e = r.unwrap_err();
    assert!(e.contains("500") && e.contains("4 tries"), "{e}");
    assert!(took < Duration::from_secs(5));

    // Never answering at all also ends.
    let srv = serve(body.clone(), vec![], Act::Silent);
    let mut o = opts();
    o.stall = Duration::from_millis(500);
    o.max_attempts = 2;
    let (r, _, _) = run(srv.url.clone(), sha(&body), n, Kind::TarBz2, dir.join("parakeet2"), Arc::new(AtomicBool::new(false)), o, Duration::from_secs(20));
    assert!(r.unwrap_err().contains("2 tries"));
}

/// v0.2.0's "stuck at the end": the speech model on the server was replaced
/// by a slightly smaller file, so the download ended 16 KB short of the
/// pinned size and v0.2.0 asked for the missing bytes forever.
#[test]
fn a_changed_file_on_the_server_is_a_clear_error_not_an_endless_loop() {
    let (body, _) = archive();
    let n = body.len() as u64;
    let pinned = n + 16_479;
    let srv = serve(body.clone(), vec![], Act::Full);
    let dir = tmpdir("changed");
    let dest = dir.join("parakeet");
    let (r, _, took) = run(srv.url.clone(), "00".repeat(32), pinned, Kind::TarBz2, dest.clone(), Arc::new(AtomicBool::new(false)), opts(), Duration::from_secs(20));
    let e = r.unwrap_err();
    assert!(e.contains("has changed") && e.contains(&n.to_string()), "{e}");
    assert_eq!(srv.hits.load(Ordering::SeqCst), 1, "no retries for a different file");
    assert!(took < Duration::from_secs(3));

    // Same, resuming an old .part (the size comes from Content-Range).
    std::fs::write(part_path(&dest, &srv.url), &body[..1000]).unwrap();
    let (r, _, _) = run(srv.url.clone(), "00".repeat(32), pinned, Kind::TarBz2, dest.clone(), Arc::new(AtomicBool::new(false)), opts(), Duration::from_secs(20));
    assert!(r.unwrap_err().contains("has changed"));

    // A server that doesn't say the size: bounded restarts, then an error.
    let srv = serve(body.clone(), vec![], Act::NoLength);
    let (r, _, took) = run(srv.url.clone(), "00".repeat(32), pinned, Kind::TarBz2, dir.join("p2"), Arc::new(AtomicBool::new(false)), opts(), Duration::from_secs(30));
    let e = r.unwrap_err();
    assert!(e.contains("different file"), "{e}");
    assert!(srv.hits.load(Ordering::SeqCst) <= 6, "hits {}", srv.hits.load(Ordering::SeqCst));
    assert!(took < Duration::from_secs(10));
}

#[test]
fn a_missing_file_fails_at_once() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/gone.tar.bz2", l.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            h.fetch_add(1, Ordering::SeqCst);
            let mut b = [0u8; 2048];
            let _ = c.read(&mut b);
            let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let dir = tmpdir("gone");
    let (r, _, _) = run(url, "00".repeat(32), 1000, Kind::TarBz2, dir.join("p"), Arc::new(AtomicBool::new(false)), opts(), Duration::from_secs(10));
    let e = r.unwrap_err();
    assert!(e.contains("404"), "{e}");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[test]
fn a_corrupt_download_is_discarded_and_leftovers_are_cleaned() {
    let (body, files) = archive();
    let n = body.len() as u64;
    let srv = serve(body.clone(), vec![], Act::Full);
    let dir = tmpdir("corrupt");
    let dest = dir.join("parakeet");
    let (r, _, _) = run(srv.url.clone(), "00".repeat(32), n, Kind::TarBz2, dest.clone(), Arc::new(AtomicBool::new(false)), opts(), Duration::from_secs(30));
    assert_eq!(r.unwrap_err(), CORRUPT);
    assert!(!dest.exists() && !extracting_path(&dest).exists() && !part_path(&dest, &srv.url).exists());

    // Leftovers from a crash mid-unpack (.extracting) and a half-filled old folder.
    std::fs::create_dir_all(extracting_path(&dest).join("junk")).unwrap();
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("tokens.txt"), b"old").unwrap();
    let (r, _, _) = run(srv.url.clone(), sha(&body), n, Kind::TarBz2, dest.clone(), Arc::new(AtomicBool::new(false)), opts(), Duration::from_secs(30));
    r.unwrap();
    check_unpacked(&dest, &files);
    assert!(!extracting_path(&dest).exists());
}

#[test]
fn single_file_models_verify_with_progress() {
    let body = noise(2_500_000, 9);
    let n = body.len() as u64;
    let srv = serve(body.clone(), vec![Act::StallAt(n - 1)], Act::Full);
    let dir = tmpdir("file");
    let dest = dir.join("model.gguf");
    let (r, ticks, _) = run(srv.url.clone(), sha(&body), n, Kind::File, dest.clone(), Arc::new(AtomicBool::new(false)), opts(), Duration::from_secs(30));
    r.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), body);
    let v: Vec<u64> = ticks.iter().filter(|t| t.phase == Phase::Verify).map(|t| t.done).collect();
    assert!(v.iter().any(|&d| d > 0) && *v.last().unwrap() == n, "{v:?}");
    assert!(!part_path(&dest, &srv.url).exists());
}

/// The real speech model (same URL and pin as src-tauri/src/models.rs; re-uploaded
/// upstream on 2026-12-25 with the encoder weights in encoder.int8.weights): the
/// one-pass hash + unpack must accept the published archive. CI runs it with
/// `-- --ignored` in release mode and prints how long each phase took.
#[test]
#[ignore]
fn real_parakeet_archive_downloads_verifies_and_unpacks() {
    let dir = tmpdir("real");
    let dest = dir.join("parakeet-tdt-0.6b-v2-int8");
    let url = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8.tar.bz2";
    let size = 482_423_982;
    let t0 = Instant::now();
    let (r, ticks, took) = run(url.into(), "32138e576b4f074155bb3c51f3a7c242c741948b5fce2c6e670cfbf43ccd4775".into(), size, Kind::TarBz2, dest.clone(), Arc::new(AtomicBool::new(false)), Opts::default(), Duration::from_secs(1500));
    r.expect("real archive");
    let first = |p: Phase| ticks.iter().position(|t| t.phase == p);
    let ex: Vec<u64> = ticks.iter().filter(|t| t.phase == Phase::Extract).map(|t| t.done).collect();
    println!("real parakeet: total {took:?} ({:?} since start), {} download ticks, {} extract ticks, extract started at tick {:?}", t0.elapsed(), ticks.iter().filter(|t| t.phase == Phase::Download).count(), ex.len(), first(Phase::Extract));
    assert!(ex.iter().filter(|&&d| d > 0).count() >= 3 && ex.windows(2).all(|w| w[1] >= w[0]) && *ex.last().unwrap() == size);
    for f in NEED.iter().chain(&["encoder.int8.weights"]) {
        let l = std::fs::metadata(dest.join(f)).unwrap().len();
        println!("  {f}: {l} bytes");
        assert!(l > 0);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
