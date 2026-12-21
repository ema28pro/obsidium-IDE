mod commands;
mod exthost_real;
mod ext_host;
mod git;
mod lsp;
mod openvsx;
mod settings;
mod state;
mod terminal;
mod watcher;

pub fn run() {
    tauri::Builder::default()
        .manage(state::AppState::default())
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
            ext_host::ext_status,
            ext_host::ext_install,
            ext_host::ext_load,
            ext_host::ext_command,
            ext_host::ext_open,
            ext_host::ext_change,
            ext_host::ext_provide,
            ext_host::ext_request,
            ext_host::ext_set_cwd,
            exthost_real::exthost_real_start,
            exthost_real::exthost_real_status,
            exthost_real::exthost_real_stop,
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

