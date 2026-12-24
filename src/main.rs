#![cfg_attr(not(test), windows_subsystem = "windows")]

mod expr;
#[cfg_attr(not(windows), allow(dead_code))]
mod files;
#[cfg(windows)]
mod input;
mod keys;
#[cfg_attr(not(windows), allow(dead_code))]
mod options;
mod player;
mod recorder;
mod script;
mod triggers;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    std::process::exit(ui::run());
}

// The tests that don't touch Windows run anywhere.
#[cfg(not(any(windows, test)))]
compile_error!("rekey only runs on Windows");
