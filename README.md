# easy-os-launcher

The **host-platform integration layer** for easyos. It runs ON a host operating
system, boots easyos in *base* mode (easyos's services as host processes), and
exposes easyos's desktop to a user over **VNC / noVNC** — so a browser (or any VNC
client) can *see and control* easyos.

```
   ┌──────────────────────────── easy-os-launcher ───────────────────────────┐
   │  platform backend (per-OS)         RFB/VNC server (this crate)            │
   │  ─────────────────────────         ──────────────────────────            │
   │  linux   : easyos base chain   ──► framebuffer ──► RFB 3.8  ──► client    │
   │  (soon)    as Linux processes      (RGBA/tiles)   raw enc.     (noVNC)   │
   │  windows / macos / android                             ▲                  │
   │  : declared seams                                      │ pointer/keys     │
   │                                          input events ─┘ back into easyos│
   └──────────────────────────────────────────────────────────────────────────┘
```

## Why a separate repo

Launching easyos on a host is **host-specific work** (process spawning, framebuffer
hand-off, input injection) and will grow per platform — Linux now, then Windows,
macOS, Android. It is also the natural home of the **remote display** feature
(VNC/noVNC). Keeping it in its own crate keeps the OS pieces (kernel, runtime,
servers) host-agnostic.

## What is real today

- **RFB 3.8 (VNC) server, from scratch** — ProtocolVersion, security type None,
  ClientInit/ServerInit, SetPixelFormat/SetEncodings (consumed), Raw encoding, and
  pointer/keyboard/ClientCutText decoding. **No libvncserver.**
- **Proven end-to-end**: `tests/rfb_e2e.rs` performs a full RFB handshake and a Raw
  framebuffer update over a real loopback TCP socket and asserts the exact wire
  bytes (including BGRX pixel order and a decoded PointerEvent).
- **Linux backend**: reads the easyos desktop's composed frame (host-fb sink) into
  the framebuffer — a byte-exact passthrough of the compositor's BGRX — and writes
  VNC input into easyos's input ring in the **real 64-byte slot layout** the
  compositor drains: `{seq:u64, etype:u32, ecode:u32, eval:u32}` in Linux evdev
  semantics (EV_ABS ABS_X/Y, EV_KEY BTN_LEFT, keysym->keycode).
- **Windows / macOS / Android backends**: declared seams implementing the same
  `PlatformBackend` trait — the VNC layer is identical; only the host glue differs.

## Build & run

```sh
cargo build
cargo test            # unit + the RFB e2e integration test
# run the VNC server (Linux backend by default):
./target/debug/easy-os-launcher --addr 0.0.0.0:5900 --size 1920x1080 \
    --fb /tmp/easyos-fb.raw --input /tmp/easyos-input.ring
# then point any VNC client at host:5900, or noVNC (add a ws<->tcp bridge).
```

## Roadmap

- **Linux display**: right now the easyos desktop chain writes the composed frame
  to a host-fb sink file which the launcher relays. Next: a shared-memory framebuffer
  (no file round-trip) and real DRM/evdev on a physical display.
- **noVNC web**: a tiny websocket↔RFB bridge + a bundled noVNC page so users just
  open a URL.
- **Windows/macOS/Android base**: implement the easyrt host backends and fill the
  corresponding `PlatformBackend`.
- **Input seam**: the launcher now speaks the exact easyos 64-byte slot / evdev
  layout; the remaining step is an input-driver stand-in (symmetric to the host-fb
  sink) that copies this host ring file into the memfd-backed ring the compositor
  maps — then VNC pointer/keys drive the desktop with no code change here.
