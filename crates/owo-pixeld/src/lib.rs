//! Zone B1 zero-network local host daemon library (`libexec/owo-pixeld`) for OwO Pixel.

#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod abilities;
pub mod config;
#[cfg(unix)]
pub mod control;
#[cfg(unix)]
pub mod ctl;
pub mod engine;
pub mod error;
pub mod paths;
#[cfg(unix)]
pub mod peer_auth;
pub mod takeover;
