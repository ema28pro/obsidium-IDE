fn main() {
    let attributes = tauri_build::Attributes::new()
        .windows_attributes(tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest")))
        .plugin(
        "workbench",
        tauri_build::InlinedPlugin::new()
            .commands(&["set_zoom", "get_zoom", "pick_open", "pick_save", "open_window", "save_theme", "toggle_devtools", "update_maximize_rect", "set_performance", "take_files"])
            .default_permission(tauri_build::DefaultPermissionRule::AllowAllCommands),
    );
    tauri_build::try_build(attributes).expect("error al generar recursos de Tauri");
}
