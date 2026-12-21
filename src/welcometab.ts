// ---------------------------------------------------------------------------
// Pestaña "Bienvenido" (dentro del editor, como VSCode): Inicio + Recientes.
// Se muestra cuando no hay archivos abiertos (o explícitamente al arrancar sin
// vault). Los recientes se guardan en settings.json (campo recent).
// ---------------------------------------------------------------------------

import { api } from "./api";
import type { Settings } from "./api";

let shown = false;

function recentsOf(s: Settings | null): string[] {
  return s?.recent ?? [];
}

function baseName(p: string): string {
  const i = Math.max(p.lastIndexOf("/"), p.lastIndexOf("\\"));
  return i >= 0 ? p.slice(i + 1) : p;
}

/** Añade una carpeta al historial de recientes (top, sin duplicados, máx 10). */
export async function pushRecent(path: string): Promise<void> {
  let current: Settings = { lastVault: null, notesVault: null, recent: [] };
  try {
    current = await api.getSettings();
  } catch {
    /* settings nuevas */
  }
  const recents = [path, ...(current.recent ?? []).filter((r) => r !== path)].slice(0, 10);
  await api.saveSettings({ ...current, recent: recents });
}

/** Muestra/oculta la pestaña Bienvenido según haya tabs de archivos abiertos. */
export function syncWelcomeTab(openTabs: number): void {
  const tab = document.getElementById("welcome-tab");
  if (!tab) return;
  const show = openTabs === 0;
  tab.classList.toggle("hidden", !show);
  shown = show;
  if (show) void renderRecents();
}

export function isWelcomeShown(): boolean {
  return shown;
}

async function renderRecents(): Promise<void> {
  const el = document.getElementById("wt-recents");
  if (!el) return;
  let recents: string[] = [];
  try {
    recents = recentsOf(await api.getSettings());
  } catch {
    /* sin settings */
  }
  el.innerHTML =
    recents.length === 0
      ? '<div class="wt-empty">Sin carpetas recientes</div>'
      : recents
          .map(
            (r) =>
              `<button class="wt-recent" data-path="${r}"><span>${baseName(r)}</span><span class="wt-path">${r}</span></button>`
          )
          .join("");
  el.querySelectorAll<HTMLButtonElement>(".wt-recent").forEach((btn) => {
    btn.addEventListener("click", () => btn.dispatchEvent(new CustomEvent("wt-open", { detail: btn.dataset.path, bubbles: true })));
  });
}

/** Inicializa botones y recientes; openFolder/openNotes lo pasa main.ts. */
export function initWelcomeTab(hooks: {
  openFolder: () => void;
  openNotes: () => void;
  newNote: () => void;
  graph: () => void;
  installExt: () => void;
  openRecent: (path: string) => void;
}): void {
  document.getElementById("wt-open-folder")?.addEventListener("click", hooks.openFolder);
  document.getElementById("wt-open-notes")?.addEventListener("click", hooks.openNotes);
  document.getElementById("wt-new-note")?.addEventListener("click", hooks.newNote);
  document.getElementById("wt-graph")?.addEventListener("click", hooks.graph);
  document.getElementById("wt-ext-install")?.addEventListener("click", hooks.installExt);
  document.getElementById("wt-recents")?.addEventListener("click", (e) => {
    const btn = (e.target as HTMLElement).closest(".wt-recent") as HTMLElement | null;
    const p = btn?.dataset.path;
    if (p) hooks.openRecent(p);
  });
}
