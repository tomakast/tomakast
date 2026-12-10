//! The crate's integration tests, one binary: each module is one of the former
//! `tests/*.rs` files.

// Its one test is of the XDG autostart entry.
#[cfg(target_os = "linux")]
mod autostart;
mod hotkeys;
