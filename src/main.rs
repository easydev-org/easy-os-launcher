//! easy-os-launcher — boot easyos in host-base mode and expose it over VNC/noVNC.
//!
//! Usage:
//!   easy-os-launcher [--addr 0.0.0.0:5900] [--size WxH] [--fb PATH] [--input PATH]
//!                    [--ws [ADDR]]
//!
//! It listens for RFB/VNC clients, handshakes, pumps the platform backend (which
//! produces the easyos framebuffer), sends dirty rectangles, and injects pointer/
//! keyboard input back into easyos.
//!
//! With `--ws [ADDR]` it ALSO listens for WebSocket clients (default 0.0.0.0:6080)
//! and bridges each to the RFB server, so **noVNC in a browser can connect directly**
//! with no external proxy.

use std::net::TcpListener;
use std::time::Duration;

use easy_launcher::platform::PlatformBackend;
use easy_launcher::rfb::RfbServer;

struct Args {
    addr: String,
    w: u16,
    h: u16,
    fb: String,
    input: String,
    ws: Option<String>,
}

fn parse_args() -> Args {
    let mut a = Args {
        addr: "0.0.0.0:5900".to_string(),
        w: 1920,
        h: 1080,
        fb: "/tmp/easyos-fb.raw".to_string(),
        input: "/tmp/easyos-input.ring".to_string(),
        ws: None,
    };
    let argv: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < argv.len() {
        match argv[i].as_str() {
            "--addr" if i + 1 < argv.len() => { a.addr = argv[i + 1].clone(); i += 2; }
            "--size" if i + 1 < argv.len() => {
                if let Some((ws, hs)) = argv[i + 1].split_once('x') {
                    a.w = ws.parse().unwrap_or(1920);
                    a.h = hs.parse().unwrap_or(1080);
                }
                i += 2;
            }
            "--fb" if i + 1 < argv.len() => { a.fb = argv[i + 1].clone(); i += 2; }
            "--input" if i + 1 < argv.len() => { a.input = argv[i + 1].clone(); i += 2; }
            "--ws" => {
                // Optional address argument; default 0.0.0.0:6080 if next token is a flag
                // or absent.
                if i + 1 < argv.len() && !argv[i + 1].starts_with("--") {
                    a.ws = Some(argv[i + 1].clone());
                    i += 2;
                } else {
                    a.ws = Some("0.0.0.0:6080".to_string());
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    a
}

fn main() {
    let args = parse_args();
    eprintln!("[easy-os-launcher] host={} size={}x{} fb={} input={}",
        easy_launcher::platform::current_platform(), args.w, args.h, args.fb, args.input);

    let mut backend: Box<dyn PlatformBackend> =
        pick_backend(args.w, args.h, &args.fb, &args.input);

    // Optional WebSocket listener: bridge each WS client to the RFB port on loopback.
    if let Some(ws_addr) = args.ws.clone() {
        let rfb_target = loopback_of(&args.addr);
        match TcpListener::bind(&ws_addr) {
            Ok(l) => {
                eprintln!("[easy-os-launcher] WebSocket (noVNC) listening on {ws_addr} -> {rfb_target}");
                std::thread::spawn(move || {
                    for conn in l.incoming() {
                        match conn {
                            Ok(sock) => {
                                let target = rfb_target.clone();
                                std::thread::spawn(move || {
                                    let _ = easy_launcher::ws::bridge(sock, &target);
                                });
                            }
                            Err(_) => break,
                        }
                    }
                });
            }
            Err(e) => eprintln!("[easy-os-launcher] bind ws {ws_addr} failed: {e}"),
        }
    }

    let listener = match TcpListener::bind(&args.addr) {
        Ok(l) => l,
        Err(e) => { eprintln!("[easy-os-launcher] bind {} failed: {e}", args.addr); std::process::exit(1); }
    };
    listener.set_nonblocking(true).ok();
    eprintln!("[easy-os-launcher] VNC listening on {} (backend={})", args.addr, backend.name());

    let mut clients: Vec<RfbServer> = Vec::new();

    loop {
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

        backend.tick();

        let mut i = 0;
        while i < clients.len() {
            let mut alive = true;
            clients[i].stream.set_nonblocking(true).ok();
            match clients[i].poll() {
                Ok(events) => { for ev in &events { backend.send_input(ev); } }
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

        std::thread::sleep(Duration::from_millis(16));
    }
}

/// Turn a bind address like `0.0.0.0:5900` into a loopback address clients can dial:
/// `127.0.0.1:5900`.
fn loopback_of(addr: &str) -> String {
    match addr.rsplit_once(':') {
        Some((_host, port)) => format!("127.0.0.1:{port}"),
        None => addr.to_string(),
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
