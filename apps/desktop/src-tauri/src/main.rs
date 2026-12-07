#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(e) = blitzdl_desktop_lib::run() {
        eprintln!("blitzdl-desktop: {e}");
        std::process::exit(1);
    }
}
