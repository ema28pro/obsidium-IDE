//! Barra de menú nativa (Archivo / Editar / Ver / Ayuda) con `tauri::menu`.
//!
//! Los ítems de Archivo/Ver/Ayuda emiten eventos Tauri que el frontend escucha
//! con `listen()` (initMenuEvents en src/main.ts): así el menú reutiliza
//! exactamente las mismas acciones que los botones y atajos de la UI.
//! Editar usa los ítems predefinidos de muda (undo/redo/cut/copy/paste).

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Wry};

type AppMenu = Menu<Wry>;

/// Construye el menú de la app (se asigna en `Builder::menu`).
pub fn build(app: &AppHandle) -> tauri::Result<AppMenu> {
    // --- Archivo ---------------------------------------------------------
    let file = Submenu::with_id(app, "submenu-file", "&Archivo", true)?;
    file.append(&MenuItem::with_id(
        app,
        "menu-open-folder",
        "&Abrir carpeta…",
        true,
        Some("CmdOrCtrl+O"),
    )?)?;
    file.append(&MenuItem::with_id(
        app,
        "menu-new-note",
        "&Nueva nota",
        true,
        None::<&str>,
    )?)?;
    file.append(&MenuItem::with_id(
        app,
        "menu-save",
        "&Guardar",
        true,
        None::<&str>,
    )?)?;
    file.append(&PredefinedMenuItem::separator(app)?)?;
    file.append(&MenuItem::with_id(
        app,
        "menu-quit",
        "&Salir",
        true,
        None::<&str>,
    )?)?;

    // --- Editar (roles nativos de muda) -----------------------------------
    let edit = Submenu::with_id(app, "submenu-edit", "&Editar", true)?;
    edit.append(&PredefinedMenuItem::undo(app, Some("&Deshacer"))?)?;
    edit.append(&PredefinedMenuItem::redo(app, Some("&Rehacer"))?)?;
    edit.append(&PredefinedMenuItem::separator(app)?)?;
    edit.append(&PredefinedMenuItem::cut(app, Some("Cu&tar"))?)?;
    edit.append(&PredefinedMenuItem::copy(app, Some("&Copiar"))?)?;
    edit.append(&PredefinedMenuItem::paste(app, Some("&Pegar"))?)?;
    edit.append(&PredefinedMenuItem::select_all(app, Some("&Seleccionar todo"))?)?;

    // --- Ver ---------------------------------------------------------------
    let view = Submenu::with_id(app, "submenu-view", "&Ver", true)?;
    view.append(&MenuItem::with_id(
        app,
        "menu-view-explorer",
        "&Explorador",
        true,
        None::<&str>,
    )?)?;
    view.append(&MenuItem::with_id(
        app,
        "menu-view-search",
        "&Búsqueda",
        true,
        None::<&str>,
    )?)?;
    view.append(&MenuItem::with_id(
        app,
        "menu-view-extensions",
        "&Extensiones",
        true,
        None::<&str>,
    )?)?;
    view.append(&MenuItem::with_id(
        app,
        "menu-view-sourcecontrol",
        "&Control de código",
        true,
        None::<&str>,
    )?)?;
    view.append(&MenuItem::with_id(
        app,
        "menu-view-terminal",
        "&Terminal (Ctrl+J)",
        true,
        None::<&str>,
    )?)?;
    view.append(&MenuItem::with_id(
        app,
        "menu-graph",
        "&Grafo del vault",
        true,
        None::<&str>,
    )?)?;

    // --- Ayuda -------------------------------------------------------------
    let help = Submenu::with_id(app, "submenu-help", "A&yuda", true)?;
    help.append(&MenuItem::with_id(
        app,
        "menu-about",
        "&Acerca de Obsidium",
        true,
        None::<&str>,
    )?)?;

    Menu::with_items(app, &[&file, &edit, &view, &help])
}
