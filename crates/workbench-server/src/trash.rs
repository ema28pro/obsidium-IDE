//! Mueve archivos y carpetas a la papelera de Windows.

use std::io;
use std::path::Path;

/// `Err` si Windows no pudo o el usuario dijo que no: el archivo sigue en su sitio y VS Code ofrece borrarlo del todo.
#[cfg(windows)]
pub fn move_to_trash(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };

    // Windows quita los puntos y espacios del final: "a.txt." borraria "a.txt".
    let ambiguous = path.components().any(|part| {
        matches!(part, std::path::Component::Normal(name) if name.to_string_lossy().ends_with(['.', ' ']))
    });
    if ambiguous || !path.is_absolute() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "La papelera no admite esta ruta"));
    }
    // Es una lista de rutas: cada una acaba en cero y la lista, en otro.
    let from: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .map(|unit| if unit == u16::from(b'/') { u16::from(b'\\') } else { unit })
        .chain([0, 0])
        .collect();
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        // Donde no hay papelera (red, archivos enormes) Windows borra del todo: que avise antes.
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT | FOF_WANTNUKEWARNING) as u16,
        ..Default::default()
    };
    // SAFETY: `from` acaba en dos ceros y vive hasta despues de la llamada; el resto de campos son nulos validos.
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 {
        return Err(io::Error::other(format!("Windows no pudo usar la papelera (codigo {code:#x})")));
    }
    if operation.fAnyOperationsAborted != 0 {
        return Err(io::Error::other("Cancelado"));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn move_to_trash(_path: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "Sin papelera en este sistema"))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_la_papelera_van_archivos_y_carpetas_enteras() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("obsidium prueba ñ.txt");
        let folder = tmp.path().join("obsidium-prueba");
        fs::write(&file, "x").unwrap();
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("dentro.txt"), "x").unwrap();
        move_to_trash(&file).unwrap();
        move_to_trash(&folder).unwrap();
        assert!(!file.exists() && !folder.exists());
    }

    #[test]
    fn un_nombre_acabado_en_punto_no_borra_a_su_vecino() {
        let tmp = tempfile::tempdir().unwrap();
        let neighbour = tmp.path().join("a.txt");
        fs::write(&neighbour, "x").unwrap();
        assert!(move_to_trash(&tmp.path().join("a.txt.")).is_err());
        assert!(neighbour.exists());
    }
}
