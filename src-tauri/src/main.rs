//! Kotoba binary entry point. All setup lives in the library (`kotoba_lib`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    kotoba_lib::run();
}
