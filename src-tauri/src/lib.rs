mod commands;
mod settings;
mod state;
mod watcher;

pub fn run() {
    tauri::Builder::default()
        .manage(state::AppState::default())
        .invoke_handler(tauri::generate_handler![
            commands::pick_vault,
            commands::open_vault,
            commands::get_index,
            commands::read_file,
            commands::save_file,
            commands::create_file,
            commands::delete_file,
            commands::rename_file,
            commands::render_markdown,
            commands::resolve_link,
            commands::search_vault,
            settings::get_settings,
            settings::save_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
