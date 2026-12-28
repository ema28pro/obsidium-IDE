#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Antes que la ventana: este mismo programa hace tambien de servidor de JSON.
    if workbench_server::serve_json() {
        return;
    }
    obsidium_lib::run()
}
