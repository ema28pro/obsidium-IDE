//! Deteccion del cursor de texto (IDC_IBEAM) demasiado claro en Windows.
//!
//! Si el usuario configuro un cursor propio fuera de %SystemRoot% que existe en disco,
//! no se toca nada. Solo se activa la correccion en temas claros cuando el cursor cargado
//! por Windows tiene bitmap de color con pixeles visibles y ningun pixel oscuro visible.

use std::path::Path;

/// Luminancia minima (0..=255) por debajo de la cual un pixel se considera oscuro.
const DARK_LUMA_THRESHOLD: u32 = 140;

/// Alfa minimo (0..=255) para considerar visible un pixel en un cursor con canal alfa.
const MIN_VISIBLE_ALPHA: u8 = 96;

/// Tamano maximo aceptado de bitmap de cursor en pixeles por lado.
#[cfg(windows)]
const MAX_CURSOR_SIDE: i32 = 512;

/// Decide si hace falta aplicar el cursor I-beam oscuro en temas claros.
pub fn needs_light_theme_ibeam_fix() -> bool {
    #[cfg(windows)]
    {
        win32::detect_light_ibeam()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Regla dura sobre el registro: devuelve `false` si el valor expandido de
/// `HKCU\Control Panel\Cursors\IBeam` apunta a un archivo existente fuera de `%SystemRoot%`.
/// En ese caso el usuario eligio su cursor y no debe reemplazarse nunca.
pub fn should_inspect_loaded_cursor<F>(
    expanded_reg_value: Option<&str>,
    system_root: &str,
    file_exists: F,
) -> bool
where
    F: Fn(&Path) -> bool,
{
    let Some(raw) = expanded_reg_value else {
        return true;
    };
    let cleaned = clean_registry_path(raw);
    if cleaned.is_empty() {
        return true;
    }
    if is_under_system_root(cleaned, system_root) {
        return true;
    }
    // Ruta fuera de %SystemRoot%: solo bloqueamos la sustitucion si el archivo existe.
    !file_exists(Path::new(cleaned))
}

/// Quita espacios y comillas envolventes que a veces aparecen en valores del registro.
fn clean_registry_path(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .map(str::trim)
        .unwrap_or(trimmed)
}

/// Normaliza una ruta Windows para comparar prefijos sin distinguir mayusculas ni barras.
fn normalize_windows_path(path: &str) -> String {
    let mut s = path.trim().replace('/', "\\");
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        s = rest.to_owned();
    } else if let Some(rest) = s.strip_prefix("\\??\\") {
        s = rest.to_owned();
    }
    while s.ends_with('\\') && s.len() > 3 {
        s.pop();
    }
    s.to_ascii_lowercase()
}

/// Comprueba si `path` esta dentro de `system_root` respetando limite de carpeta.
fn is_under_system_root(path: &str, system_root: &str) -> bool {
    let norm_root = normalize_windows_path(system_root);
    if norm_root.is_empty() {
        return false;
    }
    let norm_path = normalize_windows_path(path);
    if norm_path == norm_root {
        return true;
    }
    norm_path
        .strip_prefix(&norm_root)
        .is_some_and(|rest| rest.starts_with('\\'))
}

/// Inspecciona pixeles BGRA de 32 bpp del bitmap de color de un cursor.
/// Devuelve `true` solo si hay al menos un pixel visible y ningun pixel oscuro visible.
///
/// Si todos los bytes alfa son 0 (cursor de color antiguo sin canal alfa), usa `mask_bgra`
/// cuando esta disponible: en la mascara AND, negro (0,0,0) indica pixel visible y
/// distinto de cero indica transparente.
pub fn is_light_cursor_pixels(bgra: &[u8], mask_bgra: Option<&[u8]>) -> bool {
    if bgra.is_empty() || bgra.len() % 4 != 0 {
        return false;
    }
    let has_alpha = bgra.chunks_exact(4).any(|px| px[3] > 0);
    let mask = mask_bgra.filter(|m| m.len() == bgra.len());
    let mut visible_pixels = 0usize;

    for (idx, px) in bgra.chunks_exact(4).enumerate() {
        let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
        let (vis, cr, cg, cb) = if has_alpha {
            if a < MIN_VISIBLE_ALPHA {
                continue;
            }
            let (ur, ug, ub) = unpremultiply_if_needed(r, g, b, a);
            (true, ur, ug, ub)
        } else if let Some(mask_bytes) = mask {
            let offset = idx * 4;
            let mask_opaque = mask_bytes[offset] == 0
                && mask_bytes[offset + 1] == 0
                && mask_bytes[offset + 2] == 0;
            // Mascara 1 con color distinto de negro pide invertir el fondo, pero en cursores de
            // color la pantalla lo muestra con su color: blanco sobre blanco no se ve.
            let inverts = !mask_opaque && (r > 0 || g > 0 || b > 0);
            (mask_opaque || inverts, r as u32, g as u32, b as u32)
        } else {
            let non_black = r > 0 || g > 0 || b > 0;
            (non_black, r as u32, g as u32, b as u32)
        };

        if !vis {
            continue;
        }
        visible_pixels += 1;
        // Luminancia Rec.601 para detectar cualquier contorno o trazo oscuro.
        let luma = (299 * cr + 587 * cg + 114 * cb) / 1000;
        if luma < DARK_LUMA_THRESHOLD {
            return false;
        }
    }

    visible_pixels > 0
}

/// Deshace premultiplicacion alfa en bordes semitransparentes para no confundir
/// un borde blanco suave con un pixel oscuro.
fn unpremultiply_if_needed(r: u8, g: u8, b: u8, a: u8) -> (u32, u32, u32) {
    if a == 255 || a == 0 {
        return (r as u32, g as u32, b as u32);
    }
    if r <= a && g <= a && b <= a {
        let a32 = a as u32;
        let ur = ((r as u32) * 255 / a32).min(255);
        let ug = ((g as u32) * 255 / a32).min(255);
        let ub = ((b as u32) * 255 / a32).min(255);
        return (ur, ug, ub);
    }
    (r as u32, g as u32, b as u32)
}

#[cfg(windows)]
mod win32 {
    use super::{MAX_CURSOR_SIDE, is_light_cursor_pixels, should_inspect_loaded_cursor};
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::path::Path;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
        GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
    };
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetIconInfo, HICON, ICONINFO, IDC_IBEAM, LoadCursorW,
    };
    use windows::core::{PCWSTR, w};

    struct BitmapGuard(HBITMAP);

    impl Drop for BitmapGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` es un HBITMAP propio devuelto por GetIconInfo y no se libera antes.
                unsafe {
                    let _ = DeleteObject(HGDIOBJ::from(self.0));
                }
            }
        }
    }

    struct ScreenDcGuard(HDC);

    impl Drop for ScreenDcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` proviene de GetDC(None) y se libera exactamente una vez.
                unsafe {
                    let _ = ReleaseDC(None, self.0);
                }
            }
        }
    }

    pub(super) fn detect_light_ibeam() -> bool {
        let reg_expanded = read_registry_ibeam_path().and_then(|raw| expand_env_string(&raw));
        let sys_root = expand_env_string("%SystemRoot%")
            .or_else(|| std::env::var("SystemRoot").ok())
            .unwrap_or_else(|| "C:\\Windows".to_owned());

        if !should_inspect_loaded_cursor(reg_expanded.as_deref(), &sys_root, Path::exists) {
            return false;
        }

        inspect_system_ibeam_bitmap()
    }

    /// Lee `HKCU\Control Panel\Cursors\IBeam` sin expandir variables (se expanden aparte).
    fn read_registry_ibeam_path() -> Option<String> {
        let subkey = w!("Control Panel\\Cursors");
        let value = w!("IBeam");
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
        let mut byte_len: u32 = 0;

        // SAFETY: consulta solo el tamano del valor pasando pvdata = None.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey,
                value,
                flags,
                None,
                None,
                Some(&mut byte_len),
            )
        };
        if status != ERROR_SUCCESS || byte_len == 0 {
            return None;
        }

        let u16_len = (byte_len as usize).div_ceil(2);
        let mut buf = vec![0u16; u16_len];
        let mut written_bytes = (buf.len() * 2) as u32;

        // SAFETY: `buf` tiene al menos `written_bytes` bytes de capacidad valida para UTF-16.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey,
                value,
                flags,
                None,
                Some(buf.as_mut_ptr().cast::<c_void>()),
                Some(&mut written_bytes),
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }

        let valid_units = ((written_bytes as usize) / 2).min(buf.len());
        let slice = &buf[..valid_units];
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        Some(String::from_utf16_lossy(&slice[..end]))
    }

    /// Expande variables como `%SystemRoot%` o `%LOCALAPPDATA%` con ExpandEnvironmentStringsW.
    fn expand_env_string(input: &str) -> Option<String> {
        let wide: Vec<u16> = input.encode_utf16().chain(std::iter::once(0)).collect();
        let src = PCWSTR::from_raw(wide.as_ptr());

        // SAFETY: `wide` termina en NUL y se pide primero la longitud necesaria pasando None.
        let needed = unsafe { ExpandEnvironmentStringsW(src, None) };
        if needed == 0 {
            return None;
        }

        let mut dst = vec![0u16; needed as usize];
        // SAFETY: `wide` sigue vivo y `dst` tiene espacio suficiente para `needed` unidades UTF-16.
        let written = unsafe { ExpandEnvironmentStringsW(src, Some(&mut dst)) };
        if written == 0 || written > needed {
            return None;
        }

        let end = dst.iter().position(|&c| c == 0).unwrap_or(dst.len());
        Some(String::from_utf16_lossy(&dst[..end]))
    }

    /// Inspecciona el bitmap real cargado por `LoadCursorW(None, IDC_IBEAM)`.
    fn inspect_system_ibeam_bitmap() -> bool {
        // SAFETY: cursor compartido del sistema; no debe destruirse con DestroyCursor.
        let Ok(cursor) = (unsafe { LoadCursorW(None, IDC_IBEAM) }) else {
            return false;
        };

        let mut info = ICONINFO::default();
        // SAFETY: `cursor` es un HCURSOR valido y `info` es memoria inicializada.
        if unsafe { GetIconInfo(HICON::from(cursor), &mut info) }.is_err() {
            return false;
        }
        let color_guard = BitmapGuard(info.hbmColor);
        let mask_guard = BitmapGuard(info.hbmMask);

        // Un cursor monocromo estandar (inversor) tiene hbmColor nulo: nunca se reemplaza.
        if color_guard.0.is_invalid() {
            return false;
        }

        let Some((width, height)) = bitmap_dimensions(color_guard.0) else {
            return false;
        };
        if width <= 0 || height <= 0 || width > MAX_CURSOR_SIDE || height > MAX_CURSOR_SIDE {
            return false;
        }

        // SAFETY: GetDC(None) devuelve el DC de pantalla y ScreenDcGuard lo libera al salir.
        let dc_guard = ScreenDcGuard(unsafe { GetDC(None) });
        if dc_guard.0.is_invalid() {
            return false;
        }

        let Some(color_bgra) = read_bitmap_bgra(dc_guard.0, color_guard.0, width, height) else {
            return false;
        };

        let has_alpha = color_bgra.chunks_exact(4).any(|px| px[3] > 0);
        let mask_bgra = if !has_alpha && !mask_guard.0.is_invalid() {
            read_bitmap_bgra(dc_guard.0, mask_guard.0, width, height)
        } else {
            None
        };

        is_light_cursor_pixels(&color_bgra, mask_bgra.as_deref())
    }

    fn bitmap_dimensions(hbm: HBITMAP) -> Option<(i32, i32)> {
        let mut bmp = BITMAP::default();
        // SAFETY: `bmp` tiene el tamano exacto de BITMAP y `hbm` es un HBITMAP valido.
        let bytes = unsafe {
            GetObjectW(
                HGDIOBJ::from(hbm),
                size_of::<BITMAP>() as i32,
                Some((&mut bmp as *mut BITMAP).cast::<c_void>()),
            )
        };
        if bytes <= 0 {
            return None;
        }
        Some((bmp.bmWidth, bmp.bmHeight))
    }

    fn read_bitmap_bgra(hdc: HDC, hbm: HBITMAP, width: i32, height: i32) -> Option<Vec<u8>> {
        let pixel_count = (width as usize).checked_mul(height as usize)?;
        let byte_len = pixel_count.checked_mul(4)?;
        let mut pixels = vec![0u8; byte_len];

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Altura negativa para recibir filas de arriba hacia abajo.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        // SAFETY: `pixels` tiene capacidad exacta para `width * height * 4` bytes en formato 32bpp BI_RGB.
        let scanlines = unsafe {
            GetDIBits(
                hdc,
                hbm,
                0,
                height as u32,
                Some(pixels.as_mut_ptr().cast::<c_void>()),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        if scanlines == 0 {
            return None;
        }
        Some(pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba_pixels(items: &[(u8, u8, u8, u8)]) -> Vec<u8> {
        let mut out = Vec::with_capacity(items.len() * 4);
        for &(r, g, b, a) in items {
            out.extend_from_slice(&[b, g, r, a]);
        }
        out
    }

    #[test]
    fn detecta_cursor_blanco_sin_contorno_oscuro() {
        let pixels = rgba_pixels(&[
            (0, 0, 0, 0),
            (248, 248, 250, 255),
            (235, 240, 245, 220),
            // Borde blanco suave premultiplicado (a=128, rgb=120 => ~239 sin premultiplicar).
            (120, 120, 120, 128),
        ]);
        assert!(is_light_cursor_pixels(&pixels, None));
    }

    #[test]
    fn respeta_cursor_blanco_con_contorno_oscuro() {
        let pixels = rgba_pixels(&[
            (0, 0, 0, 0),
            (255, 255, 255, 255),
            (24, 24, 24, 255),
        ]);
        assert!(!is_light_cursor_pixels(&pixels, None));
    }

    #[test]
    fn respeta_cursor_oscuro() {
        let pixels = rgba_pixels(&[
            (0, 0, 0, 0),
            (16, 16, 16, 255),
            (40, 40, 40, 255),
        ]);
        assert!(!is_light_cursor_pixels(&pixels, None));
    }

    #[test]
    fn ignora_bitmap_vacio_o_todo_transparente() {
        assert!(!is_light_cursor_pixels(&[], None));
        let transparent = rgba_pixels(&[(255, 255, 255, 0), (255, 255, 255, 20)]);
        assert!(!is_light_cursor_pixels(&transparent, None));
    }

    #[test]
    fn soporta_cursor_color_antiguo_con_mascara_sin_alfa() {
        // Sin canal alfa (todos a=0): pixel 0 transparente (mascara blanca), pixel 1 blanco visible (mascara negra).
        let color = rgba_pixels(&[(0, 0, 0, 0), (250, 250, 250, 0)]);
        let mask = rgba_pixels(&[(255, 255, 255, 0), (0, 0, 0, 0)]);
        assert!(is_light_cursor_pixels(&color, Some(&mask)));

        // Si el pixel visible es oscuro, no se considera claro.
        let dark_color = rgba_pixels(&[(0, 0, 0, 0), (20, 20, 20, 0)]);
        assert!(!is_light_cursor_pixels(&dark_color, Some(&mask)));
    }

    #[test]
    fn cursor_de_color_que_invierte_en_blanco_cuenta_como_claro() {
        // Asi es el I-beam de reserva de Windows: sin alfa, mascara blanca y trazo blanco.
        let color = rgba_pixels(&[(0, 0, 0, 0), (255, 255, 255, 0)]);
        let mask = rgba_pixels(&[(255, 255, 255, 0), (255, 255, 255, 0)]);
        assert!(is_light_cursor_pixels(&color, Some(&mask)));
    }

    #[test]
    fn regla_dura_respeta_cursor_existente_fuera_de_systemroot() {
        let custom = r"C:\Users\usuario\AppData\Local\Microsoft\Windows\Cursors\mi_cursor_blanco.cur";
        assert!(!should_inspect_loaded_cursor(
            Some(custom),
            r"C:\Windows",
            |_| true,
        ));
    }

    #[test]
    fn regla_dura_inspecciona_si_ruta_de_usuario_fue_borrada() {
        let deleted = r"C:\Users\usuario\Cursors\borrado.cur";
        assert!(should_inspect_loaded_cursor(
            Some(deleted),
            r"C:\Windows",
            |_| false,
        ));
    }

    #[test]
    fn regla_dura_inspecciona_si_registro_vacio_o_dentro_de_systemroot() {
        assert!(should_inspect_loaded_cursor(None, r"C:\Windows", |_| true));
        assert!(should_inspect_loaded_cursor(Some("  "), r"C:\Windows", |_| true));
        assert!(should_inspect_loaded_cursor(
            Some(r"c:\windows\cursors\beam_r.cur"),
            r"C:\Windows",
            |_| true,
        ));
        assert!(should_inspect_loaded_cursor(
            Some(r#""C:/Windows/Cursors/beam_il.cur""#),
            r"C:\Windows\",
            |_| true,
        ));
    }

    #[test]
    fn prefijo_parecido_a_systemroot_no_engana_la_regla() {
        // C:\WindowsCustom NO esta dentro de C:\Windows.
        let fake_sys = r"C:\WindowsCustom\Cursors\custom.cur";
        assert!(!should_inspect_loaded_cursor(
            Some(fake_sys),
            r"C:\Windows",
            |_| true,
        ));
    }
}
