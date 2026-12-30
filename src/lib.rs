//! PotatoDeck: a custom control surface for Voicemeeter Potato.
//!
//! One source tree, two builds:
//!  * `potatodeck.exe` (src/main.rs): the standalone program, its own borderless window;
//!  * `potatodeck_embed.dll`: the same interface as a child window inside a host process (see embed.rs).

mod aim;
mod apps;
mod bake;
mod bundle;
mod colours;
mod crop;
mod deck;
mod detail;
mod draw;
mod embed;
mod eq;
mod host;
mod insert;
mod knobs;
mod lamps;
mod last;
mod layers;
mod layout;
mod menu;
mod mirror;
mod pace;
mod panelwin;
mod picker;
mod pictures;
mod recorder;
mod shared;
mod theme;
mod treat;
mod turn;
mod valedit;
mod vm;

pub use deck::standalone_main;
pub use embed::DllMain;
