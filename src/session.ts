// ---------------------------------------------------------------------------
// Persistencia de sesión estilo VSCode: al reabrir, la vista es igual que
// como la dejaste (tabs, split, modos markdown, carpetas expandidas, vista
// del sidebar). Guardado con debounce en settings.json (campo session).
// ---------------------------------------------------------------------------

import { api } from "./api";
import type { Settings } from "./api";

export interface SessionTab {
  path: string;
  col: 1 | 2;
}

export interface SessionState {
  tabs: SessionTab[];
  active: string | null;
  split: boolean;
  markdownModes: Record<string, "edit" | "preview">;
  expandedDirs: string[];
  sidebarView: string | null;
  bottomPanel: boolean;
}

let settings: Settings | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;

async function load(): Promise<Partial<SessionState>> {
  try {
    settings = await api.getSettings();
    return (settings.session as Partial<SessionState>) ?? {};
  } catch {
    settings = { lastVault: null, notesVault: null, session: null };
    return {};
  }
}

/** Guarda el estado (debounced 600ms) preservando lastVault/notesVault. */
export function saveSession(state: SessionState): void {
  clearTimeout(timer);
  timer = setTimeout(() => {
    const base: Settings = settings ?? { lastVault: null, notesVault: null, session: null };
    const next: Settings = {
      lastVault: base.lastVault,
      notesVault: base.notesVault,
      session: state as unknown as Record<string, unknown>,
    };
    void api.saveSettings(next).catch(() => {});
    settings = next;
  }, 600);
}

/** Carga el estado guardado de settings.json (una sola vez al arrancar). */
export function loadSession(): Promise<Partial<SessionState>> {
  return load();
}
