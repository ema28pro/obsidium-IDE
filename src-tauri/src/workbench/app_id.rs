//! Identidad explicita de aplicacion (AppUserModelID) para el proceso de Obsidium en Windows.
//!
//! Debe llamarse al inicio del proceso, antes de crear cualquier ventana o instancia de WebView2.
//! Adaptado de `gpui_platform_windows/src/platform.rs` (`set_app_identity`, cerca de la linea 958).
//!
//! Nota sobre el Administrador de tareas: `SetCurrentProcessExplicitAppUserModelID` define
//! la identidad para la barra de tareas, Jump Lists y notificaciones. No fuerza por si solo
//! que procesos hijo de distinto ejecutable (como `bun.exe`) se colapsen bajo "Obsidium"
//! en la pestana Procesos; vease `.agent/SUMMARY.md` para los detalles documentados por Microsoft.

/// Identificador explicito de Obsidium, alineado con `identifier` en `tauri.conf.json`.
pub const APP_USER_MODEL_ID: &str = "com.fixerr.obsidium";

/// Longitud maxima permitida por Windows para un AppUserModelID.
const MAX_AUMID_LEN: usize = 128;

/// Registra el AppUserModelID predeterminado de Obsidium si procede.
/// Nunca aborta el arranque; si falla, informa por stderr y continua.
pub fn init() {
    if let Err(error) = set_explicit_app_id(APP_USER_MODEL_ID) {
        eprintln!("[workbench] no se pudo fijar AppUserModelID: {error}");
    }
}

/// Valida y aplica un AppUserModelID explicito al proceso actual.
pub fn set_explicit_app_id(app_id: &str) -> Result<(), String> {
    let valid = validate_app_user_model_id(app_id).map_err(str::to_owned)?;
    #[cfg(windows)]
    {
        win32::apply_app_id(valid)
    }
    #[cfg(not(windows))]
    {
        let _ = valid;
        Ok(())
    }
}

/// Comprueba las reglas de formato de un AppUserModelID de Windows:
/// no vacio, maximo 128 caracteres, sin espacios ni NUL, y al menos dos segmentos separados por punto.
pub fn validate_app_user_model_id(id: &str) -> Result<&str, &'static str> {
    if id.is_empty() {
        return Err("AppUserModelID vacio");
    }
    if id.chars().count() > MAX_AUMID_LEN {
        return Err("AppUserModelID supera 128 caracteres");
    }
    if id.chars().any(|c| c.is_whitespace() || c == '\0') {
        return Err("AppUserModelID no puede contener espacios ni NUL");
    }
    let mut segments = id.split('.');
    let first = segments.next().unwrap_or("");
    let second = segments.next();
    if first.is_empty() || second.is_none() || id.split('.').any(str::is_empty) {
        return Err("AppUserModelID debe tener al menos dos segmentos no vacios separados por punto");
    }
    Ok(id)
}

#[cfg(windows)]
mod win32 {
    use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
    use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
    use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
    use windows::core::{HSTRING, PCWSTR};

    /// Devuelve `true` si el proceso ya tiene identidad de paquete (MSIX o sparse package).
    fn has_package_identity() -> bool {
        let mut len: u32 = 0;
        // SAFETY: con `packagefullname = None` y `len = 0` Windows solo comprueba si existe paquete.
        let status = unsafe { GetCurrentPackageFullName(&mut len, None) };
        status != APPMODEL_ERROR_NO_PACKAGE
    }

    pub(super) fn apply_app_id(app_id: &str) -> Result<(), String> {
        // Adaptado de `gpui_platform_windows/src/platform.rs` (set_app_identity):
        // si el proceso tiene identidad de paquete, Windows asigna el AUMID automaticamente.
        if has_package_identity() {
            return Ok(());
        }

        let wide = HSTRING::from(app_id);
        // SAFETY: `wide` vive durante toda la llamada y esta terminado en NUL UTF-16.
        unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(wide.as_ptr())) }
            .map_err(|e| format!("SetCurrentProcessExplicitAppUserModelID fallo: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acepta_identificador_de_obsidium() {
        assert_eq!(
            validate_app_user_model_id(APP_USER_MODEL_ID),
            Ok("com.fixerr.obsidium")
        );
        assert_eq!(
            validate_app_user_model_id("Fixer.Obsidium.Desktop"),
            Ok("Fixer.Obsidium.Desktop")
        );
    }

    #[test]
    fn rechaza_identificadores_invalidos() {
        assert!(validate_app_user_model_id("").is_err());
        assert!(validate_app_user_model_id("Obsidium").is_err());
        assert!(validate_app_user_model_id("com.fixerr obsidium").is_err());
        assert!(validate_app_user_model_id("com.fixerr\0.obsidium").is_err());
        assert!(validate_app_user_model_id(".com.fixerr").is_err());
        assert!(validate_app_user_model_id("com.fixerr.").is_err());
        assert!(validate_app_user_model_id("com..obsidium").is_err());

        let too_long = format!("a.{}", "b".repeat(127));
        assert!(validate_app_user_model_id(&too_long).is_err());
    }
}
