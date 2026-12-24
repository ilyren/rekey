#![cfg_attr(not(test), windows_subsystem = "windows")]

#[cfg(windows)]
mod player;
mod script;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    ui::run();
}

#[cfg(not(windows))]
compile_error!("rekey only runs on Windows");
