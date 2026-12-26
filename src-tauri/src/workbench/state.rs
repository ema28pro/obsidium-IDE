//! Estado persistente por carpeta (zoom, tamano, posicion y ultimo tema).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const MIN_ZOOM_LEVEL: i32 = -8;
pub const MAX_ZOOM_LEVEL: i32 = 8;
pub const MIN_WIDTH: u32 = 700;
pub const MIN_HEIGHT: u32 = 500;
pub const DEFAULT_THEME_BG: &str = "#1f1f1f";
pub const DEFAULT_INACTIVE_MINUTES: u32 = 5;
pub const MIN_INACTIVE_MINUTES: u32 = 1;
pub const MAX_INACTIVE_MINUTES: u32 = 120;

/// Limita los minutos de inactividad al rango permitido (1..=120).
pub fn clamp_inactive_minutes(minutes: u32) -> u32 {
    minutes.clamp(MIN_INACTIVE_MINUTES, MAX_INACTIVE_MINUTES)
}

/// Valida y convierte un color hexadecimal `#rrggbb` a `(r, g, b)`.
pub fn parse_hex_color(raw: &str) -> Option<(u8, u8, u8)> {
    let hex = raw.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

/// Codificador Base64 minimo para incrustar el icono de Obsidium sin dependencias extra.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Limita unas dimensiones guardadas al area util del monitor con mayor solapamiento
/// (o al primero si la ventana quedo fuera de pantalla tras desconectar un monitor).
pub fn clamp_bounds_to_monitors(saved: WindowBounds, monitors: &[MonitorRect]) -> Option<WindowBounds> {
    let valid: Vec<MonitorRect> = monitors
        .iter()
        .copied()
        .filter(|m| m.width > 0 && m.height > 0)
        .collect();
    if valid.is_empty() {
        return None;
    }

    let overlap_area = |m: &MonitorRect| -> i64 {
        let left = (saved.x as i64).max(m.x as i64);
        let top = (saved.y as i64).max(m.y as i64);
        let right = (saved.x as i64 + saved.width as i64).min(m.x as i64 + m.width as i64);
        let bottom = (saved.y as i64 + saved.height as i64).min(m.y as i64 + m.height as i64);
        (right - left).max(0) * (bottom - top).max(0)
    };

    let target = valid
        .iter()
        .copied()
        .max_by_key(overlap_area)
        .filter(|m| overlap_area(m) > 0)
        .unwrap_or(valid[0]);

    let width = saved.width.max(MIN_WIDTH).min(target.width);
    let height = saved.height.max(MIN_HEIGHT).min(target.height);
    let max_x = target.x as i64 + target.width as i64 - width as i64;
    let max_y = target.y as i64 + target.height as i64 - height as i64;
    let x = (saved.x as i64).clamp(target.x as i64, max_x.max(target.x as i64)) as i32;
    let y = (saved.y as i64).clamp(target.y as i64, max_y.max(target.y as i64)) as i32;

    Some(WindowBounds { x, y, width, height })
}

/// Limita el nivel de zoom al rango de VS Code (-8..=8).
pub fn clamp_zoom(level: i32) -> i32 {
    level.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL)
}

/// Factor real de escala de WebView2: `1.2 ^ level`, igual que Electron/VS Code.
pub fn zoom_factor(level: i32) -> f64 {
    1.2_f64.powi(clamp_zoom(level))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WindowEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub zoom: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_bg: Option<String>,
}

impl WindowEntry {
    pub fn bounds(&self) -> Option<WindowBounds> {
        Some(WindowBounds {
            x: self.x?,
            y: self.y?,
            width: self.width?,
            height: self.height?,
        })
    }

    pub fn set_bounds(&mut self, bounds: WindowBounds) {
        self.x = Some(bounds.x);
        self.y = Some(bounds.y);
        self.width = Some(bounds.width);
        self.height = Some(bounds.height);
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PerformanceSettings {
    #[serde(default = "default_true")]
    pub reduce_memory_when_minimized: bool,
    #[serde(default = "default_true")]
    pub reduce_memory_when_inactive: bool,
    #[serde(default = "default_inactive_minutes")]
    pub inactive_minutes: u32,
    #[serde(default)]
    pub software_rasterization: bool,
    #[serde(default)]
    pub compact_js_memory: bool,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self {
            reduce_memory_when_minimized: true,
            reduce_memory_when_inactive: true,
            inactive_minutes: DEFAULT_INACTIVE_MINUTES,
            software_rasterization: false,
            compact_js_memory: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StartupFlags {
    #[serde(default)]
    pub software_rasterization: bool,
    #[serde(default)]
    pub compact_js_memory: bool,
}

impl From<PerformanceSettings> for StartupFlags {
    fn from(s: PerformanceSettings) -> Self {
        Self {
            software_rasterization: s.software_rasterization,
            compact_js_memory: s.compact_js_memory,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StateFile {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_theme_bg: Option<String>,
    /// Claves de lo que estaba abierto (`folder_key_from_url`), para volver a abrirlo.
    #[serde(default)]
    pub open: Vec<String>,
    /// Donde estaba el selector al abrir la ultima carpeta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_dir: Option<String>,
    /// Opciones de rendimiento guardadas para los proximos arranques.
    #[serde(default)]
    pub performance: PerformanceSettings,
    /// Flags activos en la primera instancia, para que una segunda instancia los comparta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_performance: Option<StartupFlags>,
    #[serde(default)]
    pub windows: BTreeMap<String, WindowEntry>,
}

fn default_version() -> u32 {
    1
}

fn default_true() -> bool {
    true
}

fn default_inactive_minutes() -> u32 {
    DEFAULT_INACTIVE_MINUTES
}

/// Normaliza una ruta o URI de carpeta a una clave estable por ventana.
pub fn folder_key_from_str(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = trimmed.replace('\\', "/");
    let normalized = normalized.strip_prefix("//?/").unwrap_or(&normalized);
    let mut out = match normalized.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => {
            format!("/{}{}", (*drive as char).to_ascii_lowercase(), &normalized[1..])
        }
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => {
            format!("/{}{}", (*drive as char).to_ascii_lowercase(), &normalized[2..])
        }
        _ => normalized.to_owned(),
    };
    while out.len() > 1 && out.ends_with('/') {
        // Conserva la barra en `/c:/` para no dejar raiz invalida.
        if out.len() == 4 && out.as_bytes()[0] == b'/' && out.as_bytes()[2] == b':' {
            break;
        }
        out.pop();
    }
    out
}

/// Extrae la clave de carpeta o workspace de la URL del workbench.
pub fn folder_key_from_url(url: &tauri::Url) -> String {
    for (key, value) in url.query_pairs() {
        if key == "folder" {
            return folder_key_from_str(&value);
        }
        if key == "workspace" {
            let norm = folder_key_from_str(&value);
            return if norm.is_empty() {
                String::new()
            } else {
                format!("ws:{norm}")
            };
        }
    }
    String::new()
}

/// Que abrir al arrancar: lo de la ultima vez que siga existiendo, sin repetir. Vacio: una ventana sin carpeta.
pub fn restorable(open: &[String], exists: impl Fn(&str, bool) -> bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for key in open {
        let (path, is_workspace) = key.strip_prefix("ws:").map_or((key.as_str(), false), |path| (path, true));
        if !path.is_empty() && !out.contains(key) && exists(path, is_workspace) {
            out.push(key.clone());
        }
    }
    out
}

/// Anade a la URL base la carpeta o el area de trabajo de `key`.
pub fn url_for_key(base: &tauri::Url, key: &str) -> tauri::Url {
    let mut url = base.clone();
    let (name, path) = key.strip_prefix("ws:").map_or(("folder", key), |path| ("workspace", path));
    if !path.is_empty() {
        url.query_pairs_mut().append_pair(name, path);
    }
    url
}

pub struct StateStore {
    path: PathBuf,
    data: Mutex<StateFile>,
    saving: Mutex<()>,
}

impl StateStore {
    pub fn load(path: PathBuf) -> Self {
        let mut data = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<StateFile>(&text).ok())
            .unwrap_or_else(|| StateFile {
                version: 1,
                ..StateFile::default()
            });
        data.performance.inactive_minutes = clamp_inactive_minutes(data.performance.inactive_minutes);
        Self {
            path,
            data: Mutex::new(data),
            saving: Mutex::new(()),
        }
    }

    pub fn get(&self, key: &str) -> WindowEntry {
        let guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
        guard.windows.get(key).cloned().unwrap_or_default()
    }

    /// Devuelve el ultimo color de fondo guardado para esta carpeta, el global o el defecto oscuro.
    pub fn theme_bg_for(&self, key: &str) -> String {
        let guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .windows
            .get(key)
            .and_then(|e| e.theme_bg.as_deref())
            .or(guard.last_theme_bg.as_deref())
            .filter(|c| parse_hex_color(c).is_some())
            .unwrap_or(DEFAULT_THEME_BG)
            .to_owned()
    }

    pub fn set_theme_bg(&self, key: &str, hex: &str) {
        let Some((r, g, b)) = parse_hex_color(hex) else {
            return;
        };
        let normalized = format!("#{r:02x}{g:02x}{b:02x}");
        {
            let mut guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let same_global = guard.last_theme_bg.as_deref() == Some(&normalized);
            let entry = guard.windows.entry(key.to_owned()).or_default();
            if same_global && entry.theme_bg.as_deref() == Some(&normalized) {
                return;
            }
            entry.theme_bg = Some(normalized.clone());
            guard.last_theme_bg = Some(normalized);
        }
        self.save();
    }

    pub fn open(&self) -> Vec<String> {
        self.data.lock().unwrap_or_else(|e| e.into_inner()).open.clone()
    }

    pub fn set_open(&self, open: Vec<String>) {
        self.update(|data| data.open = open);
    }

    pub fn last_dir(&self) -> Option<String> {
        self.data.lock().unwrap_or_else(|e| e.into_inner()).last_dir.clone()
    }

    pub fn set_last_dir(&self, dir: String) {
        self.update(|data| data.last_dir = Some(dir));
    }

    pub fn performance(&self) -> PerformanceSettings {
        self.data.lock().unwrap_or_else(|e| e.into_inner()).performance
    }

    pub fn set_performance(&self, mut performance: PerformanceSettings) {
        performance.inactive_minutes = clamp_inactive_minutes(performance.inactive_minutes);
        self.update(|data| data.performance = performance);
    }

    pub fn active_performance(&self) -> Option<StartupFlags> {
        self.data.lock().unwrap_or_else(|e| e.into_inner()).active_performance
    }

    /// La primera instancia (`remembers`) escribe sus flags activos; la segunda los lee sin usar cambios posteriores.
    pub fn resolve_startup_flags(&self, remembers: bool) -> StartupFlags {
        if remembers {
            let flags = StartupFlags::from(self.performance());
            self.update(|data| data.active_performance = Some(flags));
            flags
        } else {
            self.active_performance().unwrap_or_else(|| StartupFlags::from(self.performance()))
        }
    }

    fn update(&self, f: impl FnOnce(&mut StateFile)) {
        {
            let mut guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let before = guard.clone();
            f(&mut guard);
            if *guard == before {
                return;
            }
        }
        self.save();
    }

    pub fn update_entry(&self, key: &str, f: impl FnOnce(&mut WindowEntry)) {
        {
            let mut guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
            let entry = guard.windows.entry(key.to_owned()).or_default();
            f(entry);
            entry.zoom = clamp_zoom(entry.zoom);
        }
        self.save();
    }

    /// De uno en uno y siempre lo ultimo: dos ventanas a la vez usarian el mismo archivo temporal.
    fn save(&self) {
        let _saving = self.saving.lock().unwrap_or_else(|e| e.into_inner());
        let snapshot = self.data.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Err(error) = write_atomic(&self.path, &snapshot) {
            eprintln!("[workbench] no se pudo guardar window-state.json: {error}");
        }
    }
}

/// Escritura segura: archivo temporal en la misma carpeta + reemplazo.
pub fn write_atomic(path: &Path, state: &StateFile) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    fs::write(&tmp, &bytes)?;
    if let Err(err) = fs::rename(&tmp, path) {
        // En Windows un destino existente puede fallar en ciertos FS: reintentar borrando primero.
        let _ = fs::remove_file(path);
        if let Err(err2) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(err2.kind().eq(&std::io::ErrorKind::NotFound).then_some(err).unwrap_or(err2));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varias_ventanas_guardan_a_la_vez() {
        let dir = std::env::temp_dir().join(format!("obsidium-guardar-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("window-state.json");
        let store = StateStore::load(path.clone());
        std::thread::scope(|scope| {
            for window in 0..8 {
                let store = &store;
                scope.spawn(move || {
                    for zoom in 1..=5 {
                        store.update_entry(&format!("/c:/{window}"), |entry| entry.zoom = zoom);
                    }
                });
            }
        });
        let saved = StateStore::load(path);
        assert!((0..8).all(|window| saved.get(&format!("/c:/{window}")).zoom == 5));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn limites_del_zoom() {
        assert_eq!(clamp_zoom(0), 0);
        assert_eq!(clamp_zoom(12), MAX_ZOOM_LEVEL);
        assert_eq!(clamp_zoom(-20), MIN_ZOOM_LEVEL);
        assert!((zoom_factor(0) - 1.0).abs() < 1e-9);
        assert!((zoom_factor(1) - 1.2).abs() < 1e-9);
        assert!((zoom_factor(-1) - (1.0 / 1.2)).abs() < 1e-9);
        assert!((zoom_factor(20) - 1.2_f64.powi(MAX_ZOOM_LEVEL)).abs() < 1e-9);
    }

    #[test]
    fn normaliza_clave_de_carpeta_y_url() {
        assert_eq!(folder_key_from_str(r"C:\Dev\Proyecto\"), "/c:/Dev/Proyecto");
        assert_eq!(folder_key_from_str(r"\\?\D:\Repo"), "/d:/Repo");
        assert_eq!(folder_key_from_str("/C:/Dev/Proyecto/"), "/c:/Dev/Proyecto");
        assert_eq!(folder_key_from_str("/c:/"), "/c:/");
        assert_eq!(folder_key_from_str(""), "");

        let url: tauri::Url = "http://127.0.0.1:28549/?tkn=abc&folder=%2FC%3A%2FMi%20Repo%2F".parse().unwrap();
        assert_eq!(folder_key_from_url(&url), "/c:/Mi Repo");

        let empty: tauri::Url = "http://127.0.0.1:28549/?tkn=abc&ew=true".parse().unwrap();
        assert_eq!(folder_key_from_url(&empty), "");

        let ws: tauri::Url = "http://127.0.0.1:28549/?tkn=abc&workspace=%2Fc%3A%2Fapp.code-workspace".parse().unwrap();
        assert_eq!(folder_key_from_url(&ws), "ws:/c:/app.code-workspace");
    }

    #[test]
    fn guarda_y_carga_estado_independiente_por_carpeta() {
        let dir = std::env::temp_dir().join(format!("obsidium-state-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("window-state.json");

        let store = StateStore::load(path.clone());
        store.update_entry("/c:/uno", |e| e.zoom = 2);
        store.update_entry("/c:/dos", |e| e.zoom = -3);
        store.update_entry("", |e| e.zoom = 99);

        let reloaded = StateStore::load(path.clone());
        assert_eq!(reloaded.get("/c:/uno").zoom, 2);
        assert_eq!(reloaded.get("/c:/dos").zoom, -3);
        assert_eq!(reloaded.get("").zoom, MAX_ZOOM_LEVEL);
        assert_eq!(reloaded.get("/c:/otro").zoom, 0);

        // JSON danado no bloquea el arranque.
        fs::write(&path, "{invalido").unwrap();
        let fallback = StateStore::load(path);
        assert_eq!(fallback.get("/c:/uno").zoom, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recuerda_lo_abierto_y_descarta_lo_borrado() {
        let dir = std::env::temp_dir().join(format!("obsidium-open-test-{}", std::process::id()));
        let path = dir.join("window-state.json");
        let store = StateStore::load(path.clone());
        assert!(store.open().is_empty() && store.last_dir().is_none());
        let keys: Vec<String> = ["/c:/a b/ñ", "", "/c:/borrada", "ws:/c:/x.code-workspace", "/c:/a b/ñ"].map(String::from).into();
        store.set_open(keys);
        store.set_last_dir("/c:/a b".into());
        let store = StateStore::load(path);
        assert_eq!(store.last_dir().as_deref(), Some("/c:/a b"));
        let kept = restorable(&store.open(), |path, is_workspace| path != "/c:/borrada" && is_workspace == path.ends_with("workspace"));
        assert_eq!(kept, ["/c:/a b/ñ", "ws:/c:/x.code-workspace"]);
        let base: tauri::Url = "http://127.0.0.1:28549/?tkn=abc".parse().unwrap();
        for key in kept {
            assert_eq!(folder_key_from_url(&url_for_key(&base, &key)), key);
        }
        assert_eq!(url_for_key(&base, ""), base);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clamp_mantiene_ventana_visible_y_rescata_fuera_de_pantalla() {
        let primary = MonitorRect { x: 0, y: 0, width: 1920, height: 1040 };
        let left = MonitorRect { x: -1920, y: 0, width: 1920, height: 1040 };

        // Dentro del monitor principal: intacta.
        let inside = WindowBounds { x: 100, y: 80, width: 1280, height: 820 };
        assert_eq!(clamp_bounds_to_monitors(inside, &[primary]), Some(inside));

        // En un monitor secundario desconectado: vuelve al principal visible.
        let offscreen = WindowBounds { x: 3000, y: 200, width: 1280, height: 820 };
        let rescued = clamp_bounds_to_monitors(offscreen, &[primary]).unwrap();
        assert!(rescued.x >= 0 && rescued.x + rescued.width as i32 <= 1920);
        assert!(rescued.y >= 0 && rescued.y + rescued.height as i32 <= 1040);

        // En monitor a la izquierda con coordenadas negativas: se conserva ahi.
        let on_left = WindowBounds { x: -1600, y: 50, width: 1200, height: 800 };
        assert_eq!(clamp_bounds_to_monitors(on_left, &[primary, left]), Some(on_left));

        // Barra de titulo por encima del borde superior y tamano mayor que la pantalla.
        let huge = WindowBounds { x: -50, y: -120, width: 3000, height: 2000 };
        assert_eq!(
            clamp_bounds_to_monitors(huge, &[primary]),
            Some(WindowBounds { x: 0, y: 0, width: 1920, height: 1040 })
        );

        // Por debajo del minimo: sube a 700x500.
        let tiny = WindowBounds { x: 50, y: 50, width: 200, height: 100 };
        assert_eq!(
            clamp_bounds_to_monitors(tiny, &[primary]),
            Some(WindowBounds { x: 50, y: 50, width: MIN_WIDTH, height: MIN_HEIGHT })
        );

        assert_eq!(clamp_bounds_to_monitors(inside, &[]), None);
    }

    #[test]
    fn parsea_color_hex_y_codifica_base64() {
        assert_eq!(parse_hex_color("#1f1f1f"), Some((31, 31, 31)));
        assert_eq!(parse_hex_color("#FFFFFF"), Some((255, 255, 255)));
        assert_eq!(parse_hex_color("#123"), None);
        assert_eq!(parse_hex_color("1f1f1f"), None);
        assert_eq!(parse_hex_color("#gggggg"), None);

        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn archivo_viejo_usa_valores_por_defecto_de_rendimiento() {
        let dir = std::env::temp_dir().join(format!("obsidium-old-perf-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("window-state.json");
        fs::write(
            &path,
            r#"{"version":1,"open":["/c:/repo"],"windows":{"/c:/repo":{"zoom":1,"maximized":true}}}"#,
        )
        .unwrap();

        let store = StateStore::load(path.clone());
        assert_eq!(
            store.performance(),
            PerformanceSettings {
                reduce_memory_when_minimized: true,
                reduce_memory_when_inactive: true,
                inactive_minutes: 5,
                software_rasterization: false,
                compact_js_memory: false,
            }
        );
        assert_eq!(store.active_performance(), None);
        assert_eq!(store.get("/c:/repo").zoom, 1);

        // Archivo con campo parcial conserva los defectos en los faltantes y acota minutos fuera de rango.
        fs::write(
            &path,
            r#"{"version":1,"performance":{"software_rasterization":true,"inactive_minutes":0}}"#,
        )
        .unwrap();
        let partial = StateStore::load(path);
        assert_eq!(
            partial.performance(),
            PerformanceSettings {
                reduce_memory_when_minimized: true,
                reduce_memory_when_inactive: true,
                inactive_minutes: 1,
                software_rasterization: true,
                compact_js_memory: false,
            }
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn segunda_instancia_usa_flags_activos_de_la_primera() {
        let dir = std::env::temp_dir().join(format!("obsidium-second-inst-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("window-state.json");

        // Primera instancia arranca con valores por defecto y los deja escritos como activos.
        let first = StateStore::load(path.clone());
        let first_flags = first.resolve_startup_flags(true);
        assert_eq!(first_flags, StartupFlags::default());

        // El usuario cambia ajustes mientras la primera instancia sigue abierta.
        first.set_performance(PerformanceSettings {
            reduce_memory_when_minimized: false,
            reduce_memory_when_inactive: false,
            inactive_minutes: 10,
            software_rasterization: true,
            compact_js_memory: true,
        });

        // Segunda instancia (`remembers == false`) debe usar los activos de la primera, no los nuevos guardados.
        let second = StateStore::load(path.clone());
        assert_eq!(second.resolve_startup_flags(false), first_flags);

        // Al reiniciar como instancia principal (`remembers == true`), ahora si adopta los guardados.
        let restarted = StateStore::load(path);
        assert_eq!(
            restarted.resolve_startup_flags(true),
            StartupFlags {
                software_rasterization: true,
                compact_js_memory: true,
            }
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
