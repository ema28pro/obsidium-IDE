// ---------------------------------------------------------------------------
// Panel inferior estilo VSCode: pestañas "PROBLEMAS" y "OUTPUT".
//
// TODO-API: no hace falta ninguna API nueva del backend. El canal OUTPUT
// escucha los eventos Tauri ya existentes "lsp-log" (payload: string) y
// "ext-log" (payload: string u objeto JSON). Los PROBLEMAS leen los
// marcadores de Monaco con monaco.editor.getModelMarkers({}).
// ---------------------------------------------------------------------------

import * as monaco from "monaco-editor";
import { listen } from "@tauri-apps/api/event";
import { basename } from "./state";
import { createTerminalShell } from "./terminal";

interface PanelHooks {
  /** Abre un archivo (y salta a la línea si se da) desde el panel. */
  openFile: (path: string, line?: number) => void;
}

const REFRESH_MS = 1000; // sondeo de marcadores con el panel abierto
const MAX_OUTPUT_LINES = 2000; // límite del historial del canal Output

let hooks: PanelHooks = { openFile: () => {} };
let panel: HTMLDivElement | null = null;
let problemsEl: HTMLDivElement | null = null;
let outputEl: HTMLDivElement | null = null;
let toggleBtn: HTMLButtonElement | null = null;
let visible = false;
let activeTab: "problems" | "output" | "terminal" = "problems";
let refreshTimer: ReturnType<typeof setInterval> | null = null;
let started = false;

// Marcadores renderizados (para resolver el clic → archivo:línea)
let rendered: Array<{ path: string; line: number }> = [];

// ---------------------------------------------------------------------------
// API pública
// ---------------------------------------------------------------------------

/** Inicializa el panel: inyecta el DOM, escucha los logs y activa el badge. */
export function initBottomPanel(h: PanelHooks): void {
  if (started) return;
  started = true;
  hooks = h;
  buildDom();
  void listenLogs();
  updateToggle();

  // El badge de la barra de estado se refresca siempre (getModelMarkers es
  // barato); la lista detallada solo se refresca con el panel abierto.
  setInterval(() => {
    if (!visible) updateToggle();
  }, REFRESH_MS);
}

/** Muestra/oculta el panel (Ctrl+J o botón de la barra de estado). */
export function togglePanel(force?: boolean): void {
  if (!panel) return;
  visible = force ?? !visible;
  panel.classList.toggle("hidden", !visible);
  if (visible) {
    refreshProblems();
    if (!refreshTimer) refreshTimer = setInterval(refreshProblems, REFRESH_MS);
  } else if (refreshTimer) {
    clearInterval(refreshTimer);
    refreshTimer = null;
  }
  updateToggle();
}

/** Escribe una línea en el canal OUTPUT con timestamp (para otros módulos). */
export function logOutput(line: string): void {
  pushOutput(line, null);
}

// ---------------------------------------------------------------------------
// DOM
// ---------------------------------------------------------------------------

function buildDom(): void {
  const main = document.getElementById("main");
  if (!main || panel) return;

  panel = document.createElement("div");
  panel.id = "bottom-panel";
  panel.className = "hidden";
  panel.innerHTML = `
    <div id="bp-header">
      <button class="ptab active" data-tab="problems">PROBLEMAS</button>
      <button class="ptab" data-tab="output">OUTPUT</button>
      <button class="ptab" data-tab="terminal">TERMINAL</button>
      <button id="bp-close" title="Cerrar panel (Ctrl+J)">✕</button>
    </div>
    <div id="bp-problems" class="bp-content"></div>
    <div id="bp-output" class="bp-content hidden"></div>
    <div id="bp-terminal" class="bp-content hidden"></div>
  `;
  main.appendChild(panel);
  problemsEl = panel.querySelector<HTMLDivElement>("#bp-problems");
  outputEl = panel.querySelector<HTMLDivElement>("#bp-output");

  // Pestañas del panel
  panel.querySelectorAll<HTMLButtonElement>(".ptab").forEach((b) => {
    b.addEventListener("click", () => selectTab(b.dataset.tab as "problems" | "output" | "terminal"));
  });
  panel.querySelector("#bp-close")?.addEventListener("click", () => togglePanel(false));

  // Botón de toggle en la barra de estado (ya existe en index.html)
  toggleBtn = document.getElementById("panel-toggle") as HTMLButtonElement | null;
  toggleBtn?.addEventListener("click", () => togglePanel());
}

function selectTab(tab: "problems" | "output" | "terminal"): void {
  activeTab = tab;
  panel?.querySelectorAll<HTMLButtonElement>(".ptab").forEach((b) => {
    b.classList.toggle("active", b.dataset.tab === tab);
  });
  problemsEl?.classList.toggle("hidden", tab !== "problems");
  outputEl?.classList.toggle("hidden", tab !== "output");
  panel
    ?.querySelector<HTMLDivElement>("#bp-terminal")
    ?.classList.toggle("hidden", tab !== "terminal");
  if (tab === "problems") refreshProblems();
  if (tab === "terminal") {
    const shell = panel?.querySelector<HTMLDivElement>("#bp-terminal");
    if (shell) createTerminalShell(shell);
  }
}

// ---------------------------------------------------------------------------
// Pestaña PROBLEMAS: marcadores Monaco de todos los modelos abiertos
// ---------------------------------------------------------------------------

/** Ruta relativa del vault a partir de la Uri del marcador. */
function markerPath(m: monaco.editor.IMarker): string {
  try {
    // Creamos los modelos con Uri.file("/" + ruta relativa).
    return decodeURIComponent(m.resource.path).replace(/^\//, "");
  } catch {
    return m.resource.path;
  }
}

function sevInfo(sev: monaco.MarkerSeverity): { icon: string; cls: string } {
  if (sev >= monaco.MarkerSeverity.Error) return { icon: "❌", cls: "err" };
  if (sev >= monaco.MarkerSeverity.Warning) return { icon: "⚠️", cls: "warn" };
  if (sev >= monaco.MarkerSeverity.Info) return { icon: "ℹ️", cls: "info" };
  return { icon: "ℹ️", cls: "hint" };
}

function esc(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** Recarga la lista de problemas agrupada por archivo. */
function refreshProblems(): void {
  if (!visible || !problemsEl) return;
  const markers = monaco.editor.getModelMarkers({});

  // Agrupar por archivo (ruta relativa al vault)
  const groups = new Map<string, monaco.editor.IMarker[]>();
  for (const m of markers) {
    const p = markerPath(m);
    const list = groups.get(p);
    if (list) list.push(m);
    else groups.set(p, [m]);
  }

  problemsEl.innerHTML = "";
  rendered = [];

  if (markers.length === 0) {
    problemsEl.innerHTML = '<div class="bp-empty">No se han detectado problemas.</div>';
    updateToggle();
    return;
  }

  const sorted = [...groups.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  for (const [path, list] of sorted) {
    list.sort((a, b) => a.startLineNumber - b.startLineNumber);

    // Cabecera del grupo: nombre de archivo + nº de marcadores
    const header = document.createElement("div");
    header.className = "pr-file";
    header.innerHTML = `<span>${esc(basename(path))}</span><span class="cnt">${list.length}</span>`;
    problemsEl.appendChild(header);

    for (const m of list) {
      const { icon, cls } = sevInfo(m.severity);
      const idx = rendered.length;
      rendered.push({ path, line: m.startLineNumber });

      const row = document.createElement("div");
      row.className = "pr-row";
      row.innerHTML =
        `<span class="p-icon ${cls}">${icon}</span>` +
        `<span class="p-msg">${esc(m.message)}</span>` +
        (m.source ? `<span class="p-src">${esc(m.source)}</span>` : "") +
        `<span class="p-loc">${esc(basename(path))}:${m.startLineNumber}</span>`;
      // Clic → abrir el archivo y saltar a la línea
      row.addEventListener("click", () => {
        const hit = rendered[idx];
        if (hit) hooks.openFile(hit.path, hit.line);
      });
      problemsEl.appendChild(row);
    }
  }
  updateToggle();
}

/** Refresca el badge ✕ n ⚠ n de la barra de estado. */
function updateToggle(): void {
  if (!toggleBtn) return;
  const markers = monaco.editor.getModelMarkers({});
  const errors = markers.filter((m) => m.severity >= monaco.MarkerSeverity.Error).length;
  const warnings = markers.filter(
    (m) => m.severity >= monaco.MarkerSeverity.Warning && m.severity < monaco.MarkerSeverity.Error
  ).length;
  toggleBtn.innerHTML =
    `<span class="pt-err" title="Errores">✕ ${errors}</span>` +
    `<span class="pt-warn" title="Advertencias">⚠ ${warnings}</span>`;
  toggleBtn.title = "Problemas / Output (Ctrl+J)";
}

// ---------------------------------------------------------------------------
// Pestaña OUTPUT: canal de logs de la app (eventos Tauri existentes)
// ---------------------------------------------------------------------------

/** Convierte un payload Tauri (string u objeto) a línea de texto. */
function fmtPayload(p: unknown): string {
  if (typeof p === "string") return p;
  if (p == null) return "";
  try {
    return JSON.stringify(p);
  } catch {
    return String(p);
  }
}

async function listenLogs(): Promise<void> {
  // Eventos ya emitidos por el backend: lsp-log (string) y ext-log
  // (string u objeto JSON del extension host).
  void listen<unknown>("lsp-log", (ev) => pushOutput(fmtPayload(ev.payload), "LSP"));
  void listen<unknown>("ext-log", (ev) => pushOutput(fmtPayload(ev.payload), "EXT"));
}

function pushOutput(line: string, source: string | null): void {
  if (!outputEl) return;
  const time = new Date().toLocaleTimeString("es-ES", { hour12: false });
  const row = document.createElement("div");
  row.className = "out-line";
  row.innerHTML =
    `<span class="out-time">[${time}]</span>` +
    (source ? `<span class="out-src">[${source}]</span>` : "") +
    `<span class="out-txt">${esc(line)}</span>`;
  outputEl.appendChild(row);

  // Limitar el historial del canal
  while (outputEl.childElementCount > MAX_OUTPUT_LINES) {
    outputEl.removeChild(outputEl.firstElementChild!);
  }
  // Autoscroll mientras la pestaña Output esté visible
  if (visible && activeTab === "output") outputEl.scrollTop = outputEl.scrollHeight;
}
