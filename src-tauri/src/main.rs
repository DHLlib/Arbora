#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod change;
mod disk;
mod project;
mod service;
fn main() {
    service::run()
}
