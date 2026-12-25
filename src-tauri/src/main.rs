#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod change;
mod associations;
mod clipboard;
mod launch;
mod shell_menu;
mod directory;
mod disk;
#[cfg_attr(windows, path = "platform/windows.rs")]
#[cfg_attr(unix, path = "platform/unix.rs")]
mod platform;
#[cfg(all(windows, feature = "portable"))]
mod portable;
mod project;
mod recent_projects;
#[cfg(windows)]
mod recycle_guard;
#[cfg(windows)]
mod root_picker;
#[cfg(test)]
mod platform_tests;
mod scan;
mod service;
fn main() {
    if launch::forward() {
        return;
    }
    service::run()
}
