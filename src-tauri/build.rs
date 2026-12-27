fn main() {
    // Windows embeds the ICO in the executable. An asset-only change must
    // rebuild that resource even when the bundle configuration is unchanged.
    println!("cargo:rerun-if-changed=icons/icon.ico");
    tauri_build::build()
}
