//! A terminal UI for browsing an Unreal Engine 2 game's packages and
//! classes, read through `usagi-runtime`: the first client of the runtime,
//! used to try its API out as it's built.
//!
//! [`App`] holds the state and draws it; `main.rs` runs it in a terminal.

mod app;
mod classes;
mod code;
mod data;
mod details;
mod fold;
mod meshes;
mod model;
mod packages;
mod polys;
mod preview;
mod text;
mod tree;
mod ui;

pub use app::{App, Tab};
pub use data::Data;
