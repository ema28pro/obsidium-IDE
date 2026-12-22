mod commands;
mod exthost_real;
mod git;
mod lsp;
mod menu;
mod openvsx;
mod settings;
mod state;
mod terminal;
mod watcher;
mod workbench;

use tauri::Emitter;

pub fn run() {
    if let Some(folder) = workbench::requested() {
        return workbench::run(folder);
    }
    tauri::Builder::default()
        .manage(state::AppState::default())
        // Barra de menú nativa (Archivo/Editar/Ver/Ayuda): los ítems emiten
        // eventos que el frontend escucha (initMenuEvents en src/main.ts).
        .menu(|app| menu::build(app))
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            match id {
                // UI del menú → el frontend decide la acción concreta.
                "menu-open-folder" | "menu-new-note" | "menu-save" | "menu-view-explorer"
                | "menu-view-search" | "menu-view-extensions" | "menu-view-sourcecontrol"
                | "menu-view-terminal" | "menu-graph" | "menu-about" => {
                    let _ = app.emit(id, ());
                }
                "menu-quit" => app.exit(0),
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::pick_vault,
            commands::pick_file,
            commands::open_vault,
            commands::get_index,
            commands::read_file,
            commands::save_file,
            commands::create_file,
            commands::delete_file,
            commands::rename_file,
            commands::render_markdown,
            commands::search_vault,
            lsp::lsp_did_open,
            lsp::lsp_did_change,
            lsp::lsp_did_save,
            lsp::lsp_did_close,
            lsp::lsp_completion,
            lsp::lsp_hover,
            lsp::lsp_diagnostics,
            lsp::lsp_status,
            openvsx::ext_install,
            exthost_real::exthost_real_start,
            exthost_real::exthost_real_status,
            exthost_real::exthost_real_stop,
            exthost_real::exthost_real_load,
            exthost_real::exthost_real_resolve,
            git::git_status,
            git::git_stage,
            git::git_unstage,
            git::git_commit,
            git::git_diff,
            git::git_show_head,
            openvsx::ext_install_from_openvsx,
            openvsx::ext_extensions_dir,
            terminal::terminal_create,
            terminal::terminal_write,
            terminal::terminal_resize,
            terminal::terminal_close,
            settings::get_settings,
            settings::save_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

