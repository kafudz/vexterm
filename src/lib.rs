#![forbid(unsafe_code)]

//! vexterm library target: terminal core, VT parser, renderer and app shell,
//! used by the `vexterm` binary (`src/main.rs`).
//!
//! This crate forbids `unsafe` in its own code (`#![forbid(unsafe_code)]`);
//! that guarantee covers only this crate — platform dependencies (winit,
//! x11rb, portable-pty, arboard, swash) contain unsafe code internally.

pub mod app;
pub mod config;
pub mod config_file;
pub mod parser;
pub mod pty;
pub mod render;
pub mod terminal;
