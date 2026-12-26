//! Halo's model downloader (no Tauri, so it can be tested on its own).
//!
//! - Resumable: bytes go to `<name>.part` next to the destination and a later
//!   call continues with an HTTP Range request (also after the app was quit).
//! - Stall watchdog: the network is read on its own thread. When no bytes
//!   arrive for `Opts::stall` (30 s), that attempt ends and the next one
//!   resumes from what is on disk. Pause works at any time, even while a
//!   read is stuck. Every attempt that brings new bytes resets the attempt
//!   counter, so only a connection that keeps failing without progress gives up.
//! - Verified: the SHA-256 of the whole download must match before anything
//!   is moved into place. A `.tar.bz2` is hashed while it is unpacked (one
//!   read instead of two) into `<dest>.extracting`, which only becomes
//!   `<dest>` once the hash matched.
//! - Progress for every phase: download (bytes received), verify (bytes
//!   hashed) and extract (compressed bytes read), so nothing sits at 0.
//! - Moving files into place retries with backoff (Windows antivirus often
//!   holds a fresh file for a moment).

use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The error text when the user paused (the cancel flag was set).
pub const PAUSED: &str = "Paused";
pub const CORRUPT: &str = "The download was corrupted, so it was discarded. Try again.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A .tar.bz2 whose single top-level folder is unpacked into `dest`.
    TarBz2,
    /// A single file saved as `dest`.
    File,
}

pub struct Job<'a> {
    pub url: &'a str,
    pub sha256: &'a str,
    pub size: u64,
    pub kind: Kind,
    /// The finished file (File) or folder (TarBz2).
    pub dest: &'a Path,
    /// Files that must be in the folder for a TarBz2 to count as ready.
    pub need: &'a [&'a str],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Download,
    Verify,
    Extract,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Download => "download",
            Phase::Verify => "verify",
            Phase::Extract => "extract",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tick {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    /// Bytes per second since the last tick (download only).
    pub rate: f64,
}

#[derive(Clone, Debug)]
pub struct Opts {
    /// No bytes for this long ends the attempt (and the next one resumes).
    pub stall: Duration,
    /// Attempts in a row without a single new byte before giving up.
    pub max_attempts: u32,
    /// First wait after a failed attempt; doubles each time up to `backoff_max`.
    pub backoff: Duration,
    pub backoff_max: Duration,
    /// How often progress is reported.
    pub tick: Duration,
    pub user_agent: String,
    /// Ignore system proxy settings (tests on 127.0.0.1).
    pub no_proxy: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            stall: Duration::from_secs(30),
            max_attempts: 8,
            backoff: Duration::from_secs(1),
            backoff_max: Duration::from_secs(15),
            tick: Duration::from_millis(200),
            user_agent: "Halo (model downloader)".into(),
            no_proxy: false,
        }
    }
}

/// `<dir>/<last part of the url>.part`
pub fn part_path(dest: &Path, url: &str) -> PathBuf {
    let name = url.rsplit('/').next().filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| file_name(dest));
    dest.with_file_name(format!("{name}.part"))
}

/// `<dest>.extracting`, the folder a TarBz2 is unpacked into first.
pub fn extracting_path(dest: &Path) -> PathBuf {
    dest.with_file_name(format!("{}.extracting", file_name(dest)))
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "model".into())
}

pub fn is_ready(job: &Job) -> bool {
    match job.kind {
        Kind::File => fs::metadata(job.dest).map(|m| m.is_file() && m.len() == job.size).unwrap_or(false),
        Kind::TarBz2 => !job.need.is_empty() && job.need.iter().all(|f| job.dest.join(f).is_file()),
    }
}

fn len(p: &Path) -> u64 {
    fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

/// The HTTP client. reqwest's blocking `timeout` is applied to every wait
/// (the response headers and each body read), so it also ends a stuck read on
/// the reader thread; the watchdog in `download_range` decides independently.
pub fn client(opts: &Opts) -> Result<reqwest::blocking::Client, String> {
    let mut b = reqwest::blocking::Client::builder()
        .user_agent(opts.user_agent.clone())
        .connect_timeout(Duration::from_secs(20))
        .timeout(Some(opts.stall))
        .tcp_keepalive(Some(Duration::from_secs(15)));
    if opts.no_proxy {
        b = b.no_proxy();
    }
    b.build().map_err(|e| e.to_string())
}

/// Download, verify and put one model in place. Returns `Err(PAUSED)` when
/// `cancel` was set; any other `Err` is a message for the user.
pub fn fetch(job: &Job, cancel: &AtomicBool, opts: &Opts, on: &mut dyn FnMut(Tick)) -> Result<(), String> {
    if let Some(dir) = job.dest.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("Couldn't create the models folder: {e}"))?;
    }
    let part = part_path(job.dest, job.url);
    if is_ready(job) {
        // A quit right after the last move can leave these behind.
        let _ = fs::remove_file(&part);
        let _ = remove_dir_retry(&extracting_path(job.dest));
        return Ok(());
    }
    let client = client(opts)?;
    download_all(&client, job, &part, cancel, opts, on)?;
    finish(job, &part, cancel, opts, on)?;
    if !is_ready(job) {
        return Err("The model files are incomplete after unpacking.".into());
    }
    Ok(())
}

fn paused(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::SeqCst)
}

/// Sleep, waking early when paused.
fn nap(d: Duration, cancel: &AtomicBool) {
    let end = Instant::now() + d;
    while Instant::now() < end && !paused(cancel) {
        std::thread::sleep(Duration::from_millis(50).min(end.saturating_duration_since(Instant::now())));
    }
}

fn download_all(client: &reqwest::blocking::Client, job: &Job, part: &Path, cancel: &AtomicBool, opts: &Opts, on: &mut dyn FnMut(Tick)) -> Result<(), String> {
    let mut have = len(part);
    if have > job.size {
        let _ = fs::remove_file(part);
        have = 0;
    }
    let mut fails = 0u32;
    while have < job.size {
        if paused(cancel) {
            return Err(PAUSED.into());
        }
        let (got, r) = download_range(client, job, part, have, cancel, opts, on);
        if paused(cancel) {
            return Err(PAUSED.into());
        }
        have = len(part);
        if have > job.size {
            // More bytes than the model has: the server sent something else.
            let _ = fs::remove_file(part);
            have = 0;
        }
        if have >= job.size {
            break;
        }
        let why = match r {
            Ok(()) => "the connection closed early".to_string(),
            Err(e) => e,
        };
        if got > 0 {
            // Progress: start counting again and resume right away.
            fails = 0;
            nap(Duration::from_millis(200), cancel);
            continue;
        }
        fails += 1;
        if fails >= opts.max_attempts {
            return Err(format!("Download failed after {fails} tries: {why}"));
        }
        let wait = opts.backoff.saturating_mul(1 << (fails - 1).min(16)).min(opts.backoff_max);
        nap(wait, cancel);
    }
    Ok(())
}

enum Msg {
    /// Status code and, for 206, where the server's range starts.
    Head(u16, Option<u64>),
    Data(Vec<u8>),
    End,
    Err(String),
}

fn range_start(v: &str) -> Option<u64> {
    // "bytes 123-456/789"
    v.trim().strip_prefix("bytes")?.trim().split('-').next()?.trim().parse().ok()
}

/// One request from `have` to the end. Returns how many new bytes reached
/// the file, and why it ended.
fn download_range(client: &reqwest::blocking::Client, job: &Job, part: &Path, have: u64, cancel: &AtomicBool, opts: &Opts, on: &mut dyn FnMut(Tick)) -> (u64, Result<(), String>) {
    let mut req = client.get(job.url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let abort = Arc::new(AtomicBool::new(false));
    let (tx, rx) = sync_channel::<Msg>(16);
    {
        let abort = abort.clone();
        std::thread::Builder::new()
            .name("halo-dl-read".into())
            .spawn(move || {
                let mut resp = match req.send() {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = tx.send(Msg::Err(describe(&e)));
                        return;
                    }
                };
                let start = resp.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(range_start);
                if tx.send(Msg::Head(resp.status().as_u16(), start)).is_err() {
                    return;
                }
                loop {
                    if abort.load(Ordering::SeqCst) {
                        return;
                    }
                    let mut buf = vec![0u8; 256 * 1024];
                    match resp.read(&mut buf) {
                        Ok(0) => {
                            let _ = tx.send(Msg::End);
                            return;
                        }
                        Ok(n) => {
                            buf.truncate(n);
                            if tx.send(Msg::Data(buf)).is_err() {
                                return;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Msg::Err(e.to_string()));
                            return;
                        }
                    }
                }
            })
            .expect("spawn download reader");
    }

    let mut file: Option<File> = None;
    let mut done = have;
    let mut got = 0u64;
    let mut last_data = Instant::now();
    let mut last_tick = Instant::now();
    let mut tick_done = done;
    let res: Result<(), String> = loop {
        if paused(cancel) {
            break Err(PAUSED.into());
        }
        if last_data.elapsed() >= opts.stall {
            break Err(format!("no data for {} s", opts.stall.as_secs_f32().round()));
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Msg::Head(status, start)) => {
                last_data = Instant::now();
                if status == 206 && have > 0 && start.map_or(true, |s| s == have) {
                    match OpenOptions::new().append(true).open(part) {
                        Ok(f) => file = Some(f),
                        Err(e) => break Err(format!("couldn't write the download: {e}")),
                    }
                    done = have;
                } else if (200..300).contains(&status) && status != 206 {
                    // A full answer (no range support): start over.
                    match File::create(part) {
                        Ok(f) => file = Some(f),
                        Err(e) => break Err(format!("couldn't write the download: {e}")),
                    }
                    done = 0;
                } else if status == 206 {
                    let _ = fs::remove_file(part);
                    break Err("the server resumed from the wrong place, starting over".into());
                } else if status == 416 {
                    let _ = fs::remove_file(part);
                    break Err("the server couldn't resume, starting over".into());
                } else {
                    break Err(format!("the server answered {status}"));
                }
                tick_done = done;
                on(Tick { phase: Phase::Download, done, total: job.size, rate: 0.0 });
            }
            Ok(Msg::Data(b)) => {
                last_data = Instant::now();
                let Some(f) = file.as_mut() else { break Err("no response".into()) };
                if let Err(e) = f.write_all(&b) {
                    break Err(format!("couldn't write the download: {e}"));
                }
                done += b.len() as u64;
                got += b.len() as u64;
                let el = last_tick.elapsed();
                if el >= opts.tick {
                    let rate = (done.saturating_sub(tick_done)) as f64 / el.as_secs_f64().max(1e-3);
                    last_tick = Instant::now();
                    tick_done = done;
                    on(Tick { phase: Phase::Download, done, total: job.size, rate });
                }
            }
            Ok(Msg::End) => break Ok(()),
            Ok(Msg::Err(e)) => break Err(e),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break Err("the connection dropped".into()),
        }
    };
    // Let the reader go (it exits on its next read, or when reqwest's own
    // timeout ends a stuck one); never wait for it here.
    abort.store(true, Ordering::SeqCst);
    drop(rx);
    if let Some(mut f) = file {
        let _ = f.flush();
    }
    on(Tick { phase: Phase::Download, done: done.min(job.size), total: job.size, rate: 0.0 });
    (got, res)
}

fn describe(e: &reqwest::Error) -> String {
    let mut s = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(x) = src {
        s = format!("{s}: {x}");
        src = x.source();
    }
    s
}

/// Reads through to `inner`, hashing every byte, reporting how many were
/// read, and stopping with an error when paused.
struct Counting<'a, R> {
    inner: R,
    hash: Sha256,
    n: u64,
    last: Instant,
    every: Duration,
    cancel: &'a AtomicBool,
    on: &'a mut dyn FnMut(u64),
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::SeqCst) {
            // Not ErrorKind::Interrupted: io::copy would just retry that.
            return Err(io::Error::new(io::ErrorKind::Other, PAUSED));
        }
        let k = self.inner.read(buf)?;
        self.hash.update(&buf[..k]);
        self.n += k as u64;
        if k == 0 || self.last.elapsed() >= self.every {
            self.last = Instant::now();
            (self.on)(self.n);
        }
        Ok(k)
    }
}

fn hex(d: impl AsRef<[u8]>) -> String {
    d.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn finish(job: &Job, part: &Path, cancel: &AtomicBool, opts: &Opts, on: &mut dyn FnMut(Tick)) -> Result<(), String> {
    let size = job.size;
    match job.kind {
        Kind::File => {
            on(Tick { phase: Phase::Verify, done: 0, total: size, rate: 0.0 });
            let digest = {
                let mut tick = |n: u64| on(Tick { phase: Phase::Verify, done: n, total: size, rate: 0.0 });
                let f = File::open(part).map_err(|e| format!("Couldn't read the download: {e}"))?;
                let mut c = Counting { inner: f, hash: Sha256::new(), n: 0, last: Instant::now(), every: opts.tick, cancel, on: &mut tick };
                if let Err(e) = io::copy(&mut c, &mut io::sink()) {
                    return Err(if paused(cancel) { PAUSED.into() } else { format!("Couldn't read the download: {e}") });
                }
                hex(c.hash.finalize())
            };
            if !digest.eq_ignore_ascii_case(job.sha256) {
                let _ = fs::remove_file(part);
                return Err(CORRUPT.into());
            }
            remove_file_retry(job.dest).map_err(|e| format!("Couldn't replace the old model file: {e}"))?;
            rename_retry(part, job.dest).map_err(|e| format!("Couldn't move the model into place: {e}"))?;
        }
        Kind::TarBz2 => {
            let tmp = extracting_path(job.dest);
            remove_dir_retry(&tmp).map_err(|e| format!("Couldn't clear an old unpack folder: {e}"))?;
            on(Tick { phase: Phase::Extract, done: 0, total: size, rate: 0.0 });
            let digest = {
                let mut tick = |n: u64| on(Tick { phase: Phase::Extract, done: n.min(size), total: size, rate: 0.0 });
                match extract_and_hash(part, &tmp, cancel, opts.tick, &mut tick) {
                    Ok(d) => d,
                    Err(e) => {
                        let _ = fs::remove_dir_all(&tmp);
                        return Err(if paused(cancel) { PAUSED.into() } else { format!("Couldn't unpack the model: {e}") });
                    }
                }
            };
            if !digest.eq_ignore_ascii_case(job.sha256) {
                let _ = fs::remove_dir_all(&tmp);
                let _ = fs::remove_file(part);
                return Err(CORRUPT.into());
            }
            let missing: Vec<&str> = job.need.iter().copied().filter(|f| !tmp.join(f).is_file()).collect();
            if !missing.is_empty() {
                let _ = fs::remove_dir_all(&tmp);
                return Err(format!("The model files are incomplete after unpacking (missing {}).", missing.join(", ")));
            }
            remove_dir_retry(job.dest).map_err(|e| format!("Couldn't replace the old model folder: {e}"))?;
            rename_retry(&tmp, job.dest).map_err(|e| format!("Couldn't move the model into place: {e}"))?;
            let _ = remove_file_retry(part);
        }
    }
    Ok(())
}

/// Unpack the files of the archive's single top-level folder into `out`
/// (no subfolders, no samples/readmes), hashing every byte of the archive.
fn extract_and_hash(archive: &Path, out: &Path, cancel: &AtomicBool, every: Duration, on: &mut dyn FnMut(u64)) -> io::Result<String> {
    fs::create_dir_all(out)?;
    let f = File::open(archive)?;
    let counting = Counting { inner: f, hash: Sha256::new(), n: 0, last: Instant::now(), every, cancel, on };
    let mut ar = tar::Archive::new(bzip2::bufread::BzDecoder::new(BufReader::with_capacity(1 << 20, counting)));
    for entry in ar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let mut comps = path.components();
        comps.next();
        let rel: PathBuf = comps.collect();
        let mut rc = rel.components();
        let (Some(Component::Normal(name)), None) = (rc.next(), rc.next()) else { continue };
        let name_s = name.to_string_lossy();
        if name_s.ends_with(".md") || !entry.header().entry_type().is_file() {
            continue;
        }
        let mut w = BufWriter::with_capacity(1 << 20, File::create(out.join(name))?);
        io::copy(&mut entry, &mut w)?;
        w.flush()?;
    }
    // Hash the rest too (tar padding, anything after the bzip2 stream).
    let mut bz = ar.into_inner();
    io::copy(&mut bz, &mut io::sink())?;
    let mut br = bz.into_inner();
    io::copy(&mut br, &mut io::sink())?;
    let c = br.into_inner();
    (c.on)(c.n);
    Ok(hex(c.hash.finalize()))
}

const WAITS_MS: [u64; 6] = [100, 250, 500, 1000, 2000, 4000];

/// Retry a file operation a few times: right after a download, Windows
/// Defender (or another scanner/indexer) can hold the file for a moment and
/// the move fails with "access denied" / "in use".
fn retry(mut f: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for w in WAITS_MS {
        match f() {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(w)),
        }
    }
    f()
}

fn ok_if_missing(r: io::Result<()>) -> io::Result<()> {
    match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

pub fn remove_dir_retry(p: &Path) -> io::Result<()> {
    if !p.exists() {
        return Ok(());
    }
    if p.is_file() {
        return remove_file_retry(p);
    }
    ok_if_missing(retry(|| fs::remove_dir_all(p)))
}

pub fn remove_file_retry(p: &Path) -> io::Result<()> {
    if !p.exists() {
        return Ok(());
    }
    if p.is_dir() {
        return ok_if_missing(retry(|| fs::remove_dir_all(p)));
    }
    ok_if_missing(retry(|| fs::remove_file(p)))
}

pub fn rename_retry(from: &Path, to: &Path) -> io::Result<()> {
    retry(|| fs::rename(from, to))
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn content_range() {
        assert_eq!(range_start("bytes 100-199/200"), Some(100));
        assert_eq!(range_start("bytes */200"), None);
    }

    #[test]
    fn paths() {
        let d = Path::new("/m/parakeet");
        assert_eq!(part_path(d, "https://x/y/model.tar.bz2"), Path::new("/m/model.tar.bz2.part"));
        assert_eq!(extracting_path(d), Path::new("/m/parakeet.extracting"));
    }
}
