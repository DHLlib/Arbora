#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod change;
mod directory;
mod disk;
#[cfg(feature = "portable")]
mod portable;
mod project;
mod recent_projects;
mod recycle_guard;
mod root_picker;
mod scan;
mod service;
fn main() {
    service::run()
}
