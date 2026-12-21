// Vista EXTENSIONS del sidebar (icono 4 de la barra de actividad).
//
//  - Lista las extensiones instaladas en `app_data/extensions`: api.extStatus()
//    devuelve los NOMBRES DE CARPETA ("nombre-versión"), que parseamos abajo.
//    (api.extRealStatus() expone ids "publisher.name" sin versión ni ruta, así
//    que no sirve para construir las rutas de activación.)
//  - Botón "activar" por extensión: api.extLoad(ruta), con la carpeta base que
//    expone el comando `ext_extensions_dir`.
//  - Botón de cabecera "Instalar .vsix…": reutiliza el flujo pick_file →
//    ext_install → ext_load que antes vivía inline en main.ts (aquí compartido).
//  - Instalación por id desde Open VSX: api.extInstallFromOpenvsx(id).

import { api } from "./api";
import type { OpenVsxInstallResult } from "./api";

// ---------------------------------------------------------------------------
// Estado de la vista
// ---------------------------------------------------------------------------

interface InstalledExt {
  folder: string;
  name: string;
  version: string | null;
  path: string;
}

let extensionsDir: string | null = null;
let installed: InstalledExt[] = [];
let refreshing = false;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/** "prettier-vscode-11.0.4" → { name: "prettier-vscode", version: "11.0.4" }. */
function parseFolder(folder: string): { name: string; version: string | null } {
  const i = folder.lastIndexOf("-");
  if (i > 0 && /^\d/.test(folder.slice(i + 1))) {
    return { name: folder.slice(0, i), version: folder.slice(i + 1) };
  }
  return { name: folder, version: null };
}

/** Une la carpeta base con el nombre de carpeta de la extensión. */
function extPath(dir: string, folder: string): string {
  const sep = dir.includes("\\") ? "\\" : "/";
  return dir.replace(/[\\/]+$/, "") + sep + folder;
}

/** Resumen "activada + compatibilidad" tras ext_load (compartido). */
function describeLoaded(loaded: NonNullable<Awaited<ReturnType<typeof api.extLoad>>>): string {
  const rep = loaded.compatibility;
  return [
    `✅ ${loaded.name} v${loaded.version} — activada`,
    loaded.commands.length ? `Comandos: ${loaded.commands.join(", ")}` : "Sin comandos",
    rep?.supported?.length ? `Soportado: ${rep.supported.join(", ")}` : "",
    rep?.unsupported?.length ? `⚠ Sin soporte aún: ${rep.unsupported.join(", ")}` : "",
  ]
    .filter(Boolean)
    .join("\n");
}

// ---------------------------------------------------------------------------
// Instalación compartida: .vsix local (antes en main.ts)
// ---------------------------------------------------------------------------

/** Flujo pick_file → ext_install → ext_load → alerta con compatibilidad. */
export async function installExtension(): Promise<void> {
  const file = await api.pickFile();
  if (!file) return;
  try {
    const res = await api.extInstall(file);
    const loaded = await api.extLoad(String(res.path));
    if (!loaded) return;
    alert(describeLoaded(loaded));
    await refreshExtensionsView();
  } catch (e) {
    alert(`No se pudo instalar: ${e}`);
  }
}

// ---------------------------------------------------------------------------
// Instalación desde Open VSX por id
// ---------------------------------------------------------------------------

async function installFromOpenVsx(id: string): Promise<void> {
  try {
    const res: OpenVsxInstallResult = await api.extInstallFromOpenvsx(id);
    const lines = [
      `✅ ${res.displayName || res.name} v${res.version} — instalada desde Open VSX`,
      res.description ? res.description : "",
      `Carpeta: ${res.path}`,
      "Pulsa «Activar» en la lista para cargarla en el extension host.",
    ].filter(Boolean);
    alert(lines.join("\n"));
    await refreshExtensionsView();
  } catch (e) {
    alert(`No se pudo instalar "${id}" desde Open VSX: ${e}`);
  }
}

// ---------------------------------------------------------------------------
// Render
// ---------------------------------------------------------------------------

function render(): void {
  const list = document.getElementById("ext-list");
  const badge = document.getElementById("ext-count-badge");
  if (!list || !badge) return;
  badge.hidden = installed.length === 0;
  badge.textContent = String(installed.length);
  list.innerHTML = "";

  if (!installed.length) {
    const empty = document.createElement("div");
    empty.className = "sc-empty";
    empty.textContent = "No hay extensiones instaladas. Instala un .vsix o tráelas de Open VSX por id.";
    list.appendChild(empty);
    return;
  }

  for (const ext of installed) {
    const row = document.createElement("div");
    row.className = "ext-item";

    const label = document.createElement("span");
    label.className = "lbl";
    label.textContent = ext.name;
    label.title = ext.folder;
    row.appendChild(label);

    if (ext.version) {
      const ver = document.createElement("span");
      ver.className = "ver";
      ver.textContent = `v${ext.version}`;
      row.appendChild(ver);
    }

    // TODO-API: extLoad espera la ruta absoluta de la carpeta; la construimos
    // con ext_extensions_dir. No hay (todavía) un comando que devuelva la ruta
    // de una extensión por id/nombre, ni estado "activada" por extensión.
    const activate = document.createElement("button");
    activate.className = "act-btn";
    activate.textContent = "Activar";
    activate.title = `Cargar en el extension host: ${ext.path}`;
    activate.addEventListener("click", async (ev) => {
      ev.stopPropagation();
      const loaded = await api.extLoad(ext.path);
      if (loaded) alert(describeLoaded(loaded));
    });
    row.appendChild(activate);

    list.appendChild(row);
  }
}

/** Recarga la lista de carpetas de extensiones instaladas. */
export async function refreshExtensionsView(): Promise<void> {
  if (refreshing) return;
  refreshing = true;
  try {
    const [st, dir] = await Promise.all([
      api.extStatus().catch(() => null),
      api.extExtensionsDir().catch(() => null),
    ]);
    extensionsDir = dir ?? extensionsDir;
    const folders = st?.extensions ?? [];
    installed = folders.map((folder) => {
      const { name, version } = parseFolder(folder);
      return {
        folder,
        name,
        version,
        path: extensionsDir ? extPath(extensionsDir, folder) : folder,
      };
    });
  } finally {
    refreshing = false;
  }
  render();
}

// ---------------------------------------------------------------------------
// Init
// ---------------------------------------------------------------------------

export function initExtensionsView(): void {
  document.getElementById("btn-ext-vsix")?.addEventListener("click", () => void installExtension());

  const input = document.getElementById("ovsx-id") as HTMLInputElement | null;
  const installBtn = document.getElementById("btn-ext-ovsx");
  const run = () => {
    const id = input?.value.trim() ?? "";
    if (!id) return;
    void installFromOpenVsx(id);
  };
  installBtn?.addEventListener("click", run);
  input?.addEventListener("keydown", (e) => {
    if (e.key === "Enter") run();
  });

  void refreshExtensionsView();
}
