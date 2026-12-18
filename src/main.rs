#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod model;
#[cfg(any(windows, test))]
mod picture;
#[cfg(any(windows, test))]
mod preferences;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
fn main() {
    windows::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("copy-hud requires Windows.");
}
