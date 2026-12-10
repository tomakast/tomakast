//! The crate's integration tests, one binary: each module is one of the former
//! `tests/*.rs` files.

mod action_panel;
mod detail_grid;
mod filter_bar;
#[path = "support/font_recorder.rs"]
mod font_recorder;
mod form;
mod home_edit;
mod hotkeys;
mod launcher_view;
mod leader_window;
mod list_grid;
mod markdown;
mod plugin_image;
mod preview;
mod raster;
mod scratchpad;
mod settings;
mod settings_perf;
mod stack;
mod strip;
