// Vista EXTENSIONS del sidebar (icono 4 de la barra de actividad).
//
//  - Lista las extensiones instaladas en `app_data/extensions`: las devuelve
//    api.extRealStatus() como { folder, path } (carpetas "nombre-versión").
//  - Estado del host real: `running` (extension host REAL de VSCode) y los ids
//    escaneados/activados ("publisher.name").
//  - Botón "activar" por extensión: api.extRealLoad(ruta) — escanea el
//    manifiesto y, si el host ya está corriendo, pide reiniciarlo para
//    cargarla (el host real activa las extensiones al arrancar).
//  - Botón de cabecera "Instalar .vsix…": flujo pick_file → ext_install →
//    exthost_real_load (compartido con la paleta de comandos).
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

let installed: InstalledExt[] = [];
let running = false;
let activatedIds: string[] = [];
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

/** Resumen tras exthost_real_load (compartido). */
function describeLoaded(loaded: NonNullable<Awaited<ReturnType<typeof api.extRealLoad>>>): string {
  return [
    `✅ ${loaded.name} v${loaded.version}${loaded.activated ? " — activada" : " — instalada"}`,
    loaded.commands.length ? `Comandos: ${loaded.commands.join(", ")}` : "Sin comandos",
    loaded.restartNeeded
      ? "⚠ Reinicia el extension host (reabre la carpeta) para cargarla en el host real."
      : "",
  ]
    .filter(Boolean)
    .join("\n");
}

// ---------------------------------------------------------------------------
// Instalación compartida: .vsix local (antes en main.ts)
// ---------------------------------------------------------------------------

/** Flujo pick_file → ext_install → exthost_real_load → alerta con resumen. */
export async function installExtension(): Promise<void> {
  const file = await api.pickFile();
  if (!file) return;
  try {
    const res = await api.extInstall(file);
    const loaded = await api.extRealLoad(String(res.path));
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
      "Pulsa «Activar» en la lista para cargarla en el extension host real.",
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

  const header = document.createElement("div");
  header.className = "sc-empty";
  header.textContent = running
    ? `Extension host real activo (${activatedIds.length} escaneada(s)).`
    : "Extension host real detenido (arranca al abrir una carpeta).";
  list.appendChild(header);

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

    // TODO-API: el host real activa las extensiones escaneadas al arrancar
    // ($startExtensionHost); no hay (todavía) un canal para activar una
    // extensión nueva en caliente, así que exthost_real_load escanea el
    // manifiesto y avisa si hace falta reiniciar el host.
    const activate = document.createElement("button");
    activate.className = "act-btn";
    activate.textContent = "Activar";
    activate.title = `Cargar en el extension host real: ${ext.path}`;
    activate.addEventListener("click", async (ev) => {
      ev.stopPropagation();
      const loaded = await api.extRealLoad(ext.path);
      if (loaded) alert(describeLoaded(loaded));
    });
    row.appendChild(activate);

    list.appendChild(row);
  }
}

/** Recarga la lista de extensiones instaladas + estado del host real. */
export async function refreshExtensionsView(): Promise<void> {
  if (refreshing) return;
  refreshing = true;
  try {
    const st = await api.extRealStatus();
    running = st?.running === true;
    activatedIds = st?.extensions ?? [];
    installed = (st?.installed ?? []).map(({ folder, path }) => {
      const { name, version } = parseFolder(folder);
      return { folder, name, version, path };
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
