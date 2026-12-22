//! PotatoDeck, the standalone program. Everything lives in the library, which also builds the embedded
//! edition (`potatodeck_embed.dll`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> windows::core::Result<()> {
    potatodeck_embed::standalone_main()
}
