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
- **WebSocket ⇄ RFB bridge, from scratch** — an RFC 6455 server handshake
  (SHA-1 + base64 accept token, verified against the RFC 6455 example) and binary
  frame wrapping, so **noVNC in a browser connects directly** with no external proxy.
- **Proven end-to-end**: `tests/rfb_e2e.rs` performs a full RFB handshake and a Raw
  framebuffer update over a real loopback TCP socket and asserts the exact wire
  bytes (including BGRX pixel order and a decoded PointerEvent).
- **Proven through the browser path**: `tests/ws_e2e.rs` does the RFC 6455 upgrade
  and then the whole RFB handshake *inside WebSocket frames* through the bridge and
  checks the pixel.
- **Proven on the real binary, in CI**: `tests/launcher_bin_e2e.rs` spawns the
  actual `easy-os-launcher` process, connects over TCP, does the RFB handshake,
  requests a frame and asserts **every pixel** equals the compositor-format source
  frame byte-for-byte, then sends a pointer+key event and asserts the exact
  easyos 64-byte input-ring slots (`ABS_X=10, ABS_Y=5, BTN_LEFT=1, keycode 'a'=1`).
  This runs on every `cargo test`, so the Linux backend's frame relay and input
  injection are verified on a clean runner, not only by hand.
- **Linux backend**: reads the easyos desktop's composed frame (host-fb sink) into
  the framebuffer — a byte-exact passthrough of the compositor's BGRX — and writes
  VNC input into easyos's input ring in the **real 64-byte slot layout** the
  compositor drains: `{seq:u64, etype:u32, ecode:u32, eval:u32}` in Linux evdev
  semantics (EV_ABS ABS_X/Y, EV_KEY BTN_LEFT, keysym->keycode).
- **Windows / macOS / Android backends**: declared seams implementing the same
  `PlatformBackend` trait — the VNC layer is identical; only the host glue differs.

### Verified against a REAL desktop frame

The relay is not only tested against synthetic images. A full run of the easyos
base-linux desktop chain (`base_linux_desktop.sh`: real init -> compositor ->
wayland client -> host-fb sink) produces a 1920x1080 ARGB frame. Reconstructing
the framebuffer from the Raw rectangles the VNC server sends is **byte-identical**
to that `fb.raw` (8,294,400 bytes, all 2,073,600 pixels) — background, tiled
window decorations and the client blit included. The frame is redrawn by
`desktop::draw_background` + `tile` + `draw_decorations` + `blit_client`, i.e. a
real composited desktop (this is still an early renderer: title-bar text/icons are
not drawn yet and the client shm content is a stand-in on base-linux).

Two bugs found and fixed while proving this:
- the launcher was forcing the RFB X/alpha byte to 0, so every pixel differed in
  byte 3 from a real ARGB frame (RGB was right, byte 3 was not). Now 0xAARRGGBB is
  carried through end to end.
- (in easyrt / servers, not this repo) the host-fb sink could report PRESENTED
  without ever writing a pixel because `host_open` lacked `O_CREAT`; fixed so the
  desktop chain's own PASS is trustworthy.

## Build & run

```sh
cargo build
cargo test            # unit + the RFB e2e integration test
# run the VNC server (Linux backend by default), plus the noVNC WebSocket bridge:
./target/debug/easy-os-launcher --addr 0.0.0.0:5900 --size 1920x1080 \
    --fb /tmp/easyos-fb.raw --input /tmp/easyos-input.ring --ws 0.0.0.0:6080
# any VNC client -> host:5900; a browser running noVNC -> ws://host:6080 (no proxy).
```

## Scope & known boundaries

This repo is the **no-KVM host-integration path only**: easyos's services run as
native host processes (base-linux) and the launcher exposes/controls them over
VNC. It deliberately does **not** boot the microkernel under QEMU/KVM — that is
the job of the `easy-os-kernel` and `easy-os-servers` repos (their regress
workflow already boots the real kernel + the full service set).

What is and is not covered here:

- **Linux x86_64**: full path real — base-linux product chain -> real fb.raw ->
  launcher -> VNC, byte-for-byte frame + real input-ring slots (see the `e2e`
  workflow's `launcher-base` job).
- **Linux arm64**: the launcher itself builds and its tests pass on
  `ubuntu-26.04-arm` (`ci` workflow). But an end-to-end **easyos-on-arm** run is
  not covered, because the easyos kernel/runtime were x86_64-only. The kernel
  repo now has aarch64/riscv64 *bring-up* kernels (boot + device-tree + UART,
  verified under QEMU TCG), but the full microkernel + services on arm are not
  yet ported, so there is nothing to launch there through this repo.
- **Windows / macOS / Android**: `PlatformBackend` seams exist; not implemented.
- **Real desktop content**: the base-linux compositor's frame is a genuine
  composite (background + window decorations) but still an early renderer (no
  title-bar text/icons yet).

## Roadmap

- **Linux display**: right now the easyos desktop chain writes the composed frame
  to a host-fb sink file which the launcher relays. Next: a shared-memory framebuffer
  (no file round-trip) and real DRM/evdev on a physical display.
- **noVNC page**: the ws↔RFB bridge is done; next is serving a bundled noVNC page so
  users just open a URL instead of loading noVNC themselves.
- **Windows/macOS/Android base**: implement the easyrt host backends and fill the
  corresponding `PlatformBackend`.
- **Input seam**: the launcher now speaks the exact easyos 64-byte slot / evdev
  layout; the remaining step is an input-driver stand-in (symmetric to the host-fb
  sink) that copies this host ring file into the memfd-backed ring the compositor
  maps — then VNC pointer/keys drive the desktop with no code change here.
