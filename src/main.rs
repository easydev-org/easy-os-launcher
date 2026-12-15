//! easy-os-launcher — boot easyos in host-base mode and expose it over VNC/noVNC.
//!
//! Usage:
//!   easy-os-launcher [--addr 0.0.0.0:5900] [--size WxH] [--fb PATH] [--input PATH]
//!
//! It listens for RFB/VNC clients, handshakes, pumps the platform backend (which
//! produces the easyos framebuffer), sends dirty rectangles, and injects pointer/
//! keyboard input back into easyos. A browser can attach via noVNC pointed at this
//! address (a websocket<->TCP bridge is the only extra piece for pure browser use).

use std::net::TcpListener;
use std::time::Duration;

use easy_launcher::platform::PlatformBackend;
use easy_launcher::rfb::RfbServer;

fn parse_args() -> (String, u16, u16, String, String) {
    let mut addr = "0.0.0.0:5900".to_string();
    let mut w = 1920u16;
    let mut h = 1080u16;
    let mut fb = "/tmp/easyos-fb.raw".to_string();
    let mut input = "/tmp/easyos-input.ring".to_string();
    let a: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "--addr" if i + 1 < a.len() => { addr = a[i + 1].clone(); i += 2; }
            "--size" if i + 1 < a.len() => {
                if let Some((ws, hs)) = a[i + 1].split_once('x') {
                    w = ws.parse().unwrap_or(1920);
                    h = hs.parse().unwrap_or(1080);
                }
                i += 2;
            }
            "--fb" if i + 1 < a.len() => { fb = a[i + 1].clone(); i += 2; }
            "--input" if i + 1 < a.len() => { input = a[i + 1].clone(); i += 2; }
            _ => i += 1,
        }
    }
    (addr, w, h, fb, input)
}

fn main() {
    let (addr, w, h, fb_path, input_path) = parse_args();
    eprintln!("[easy-os-launcher] host={} size={}x{} fb={} input={}",
        easy_launcher::platform::current_platform(), w, h, fb_path, input_path);

    // Pick the backend for this host.
    let mut backend: Box<dyn PlatformBackend> = pick_backend(w, h, &fb_path, &input_path);

    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => { eprintln!("[easy-os-launcher] bind {addr} failed: {e}"); std::process::exit(1); }
    };
    listener.set_nonblocking(true).ok();
    eprintln!("[easy-os-launcher] VNC listening on {addr} (backend={})", backend.name());

    let mut clients: Vec<RfbServer> = Vec::new();

    loop {
        // Accept new VNC clients.
        match listener.accept() {
            Ok((sock, peer)) => {
                eprintln!("[easy-os-launcher] client {peer} connecting");
                match RfbServer::handshake(sock, backend.framebuffer()) {
                    Ok(srv) => { eprintln!("[easy-os-launcher] client {peer} handshook"); clients.push(srv); }
                    Err(e) => eprintln!("[easy-os-launcher] handshake {peer} failed: {e}"),
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => eprintln!("[easy-os-launcher] accept error: {e}"),
        }

        // Pump the easyos backend (refresh the framebuffer).
        backend.tick();

        // Service each client: read its messages (decode input), then send updates.
        let mut i = 0;
        while i < clients.len() {
            let mut alive = true;
            // Non-blocking poll of one message per iteration keeps this responsive.
            clients[i].stream.set_nonblocking(true).ok();
            match clients[i].poll() {
                Ok(events) => {
                    for ev in &events { backend.send_input(ev); }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => { alive = false; }
            }
            clients[i].stream.set_nonblocking(false).ok();
            if alive {
                match clients[i].serve_update(backend.framebuffer()) {
                    Ok(_) => {}
                    Err(_) => { alive = false; }
                }
            }
            if !alive {
                eprintln!("[easy-os-launcher] client disconnected");
                clients.swap_remove(i);
            } else {
                i += 1;
            }
        }

        std::thread::sleep(Duration::from_millis(16)); // ~60 Hz loop
    }
}

#[cfg(target_os = "linux")]
fn pick_backend(w: u16, h: u16, fb: &str, input: &str) -> Box<dyn PlatformBackend> {
    Box::new(easy_launcher::platform::linux::LinuxBackend::new(w, h, fb, input))
}
#[cfg(target_os = "windows")]
fn pick_backend(w: u16, h: u16, _fb: &str, _input: &str) -> Box<dyn PlatformBackend> {
    Box::new(easy_launcher::platform::windows::WindowsBackend::new(w, h))
}
#[cfg(target_os = "macos")]
fn pick_backend(w: u16, h: u16, _fb: &str, _input: &str) -> Box<dyn PlatformBackend> {
    Box::new(easy_launcher::platform::macos::MacosBackend::new(w, h))
}
#[cfg(target_os = "android")]
fn pick_backend(w: u16, h: u16, _fb: &str, _input: &str) -> Box<dyn PlatformBackend> {
    Box::new(easy_launcher::platform::android::AndroidBackend::new(w, h))
}
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos", target_os = "android")))]
fn pick_backend(w: u16, h: u16, _fb: &str, _input: &str) -> Box<dyn PlatformBackend> {
    Box::new(easy_launcher::platform::linux::LinuxBackend::new(w, h, "/tmp/easyos-fb.raw", "/tmp/easyos-input.ring"))
}
