fn main() {
    // Naming the commands puts them under the permission system, so only the main window can call them.
    let commands = tauri_build::AppManifest::new().commands(&[
        "rpc",
        "session_open",
        "session_send",
        "open_web",
        "open_console",
        "website_links",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands))
        .expect("the build configuration is valid");
}
