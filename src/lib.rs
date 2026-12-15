//! easy-os-launcher — host-platform integration for easyos.
//!
//! This crate runs ON a host operating system and drives easyos in "base" mode (its
//! services as host processes), then exposes easyos's framebuffer + input to a user
//! over **VNC / noVNC** so a web browser can see and control the desktop.
//!
//! Layers:
//!   * [`fb`]       — the framebuffer model (RGBA, dirty tracking) the display backend fills.
//!   * [`input`]    — normalized input events (pointer/keyboard) fed into easyos's input ring.
//!   * [`rfb`]      — a from-scratch RFB 3.8 (VNC) server: handshake, pixel formats,
//!                    raw encoding, and the input messages. No libvncserver.
//!   * [`platform`] — per-OS base backends (linux/windows/macos/android). Each boots
//!                    easyos and produces a framebuffer + consumes input.
//!
//! The protocol core (`rfb`) is host-agnostic and unit-testable end-to-end over a real
//! TCP socket; the `platform` backends bind it to concrete host facilities.

pub mod fb;
pub mod input;
pub mod rfb;
pub mod ws;
pub mod platform;
