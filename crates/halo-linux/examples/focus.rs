//! Print what Halo sees as the focused field every second (manual AT-SPI check).
fn main() {
    halo_linux::set_data_dir(std::env::temp_dir().join("halo-focus-example"));
    let _ = halo_linux::start_hook(Box::new(|e| println!("key: {e:?}")));
    for _ in 0..std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(10) {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if std::env::var_os("RAW").is_some() {
            println!("raw: {:?}", halo_linux::atspi_focused());
        }
        let f = halo_linux::focus_info();
        let t = halo_core::field::classify(&f, false);
        println!("{:?} {:?} app={} | role={} name={:?} title={:?} ro={} pw={}", t.kind, t.method, t.app, f.control_type, f.name, f.window_title, f.read_only, f.is_password);
    }
}
