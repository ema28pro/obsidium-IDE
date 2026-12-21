// Vista SOURCE CONTROL del sidebar (icono 5 de la barra de actividad).
//
//  - Caja de mensaje de commit + botón ✓ (git_commit; autor del git config).
//  - Lista de cambios agrupados Staged / Changes con badge de cantidad y
//    colores estilo VSCode (M amarillo, D rojo, U/A verde, R rosa).
//  - Por archivo: clic → diff en un Monaco DiffEditor (modal flotante:
//    original = texto en HEAD vía git_show_head, modificado = archivo actual
//    vía api.readFile); botones + (stage) / − (unstage). Descartar NO: es una
//    acción destructiva y se omite a propósito.
//  - Refresco: evento "vault-changed" del watcher + tras cada acción propia.

import * as monaco from "monaco-editor";
import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import type { GitChange } from "./api";
import { state } from "./state";
import { languageIdFor } from "./editor";

// ---------------------------------------------------------------------------
// Estado
// ---------------------------------------------------------------------------

let changes: GitChange[] = [];
let lastError: string | null = null;
let refreshing = false;

// ---------------------------------------------------------------------------
// Refresco
// ---------------------------------------------------------------------------

export async function refreshSourceControl(): Promise<void> {
  if (!state.root) {
    changes = [];
    lastError = null;
    render();
    return;
  }
  if (refreshing) return;
  refreshing = true;
  try {
    changes = await api.gitStatus(state.root);
    lastError = null;
  } catch (e) {
    changes = [];
    lastError = String(e);
  } finally {
    refreshing = false;
  }
  render();
}

// ---------------------------------------------------------------------------
// Acciones
// ---------------------------------------------------------------------------

async function stage(path: string, staged: boolean): Promise<void> {
  const root = state.root;
  if (!root) return;
  try {
    if (staged) await api.gitUnstage(root, [path]);
    else await api.gitStage(root, [path]);
  } catch (e) {
    alert(`git falló: ${e}`);
  }
  await refreshSourceControl();
}

async function commit(message: string): Promise<void> {
  const root = state.root;
  if (!root) return;
  if (!message.trim()) {
    alert("Escribe un mensaje de commit.");
    return;
  }
  try {
    const res = await api.gitCommit(root, message);
    if (input) input.value = "";
    alert(res.output || "Commit creado.");
  } catch (e) {
    alert(`No se pudo commitear: ${e}`);
  }
  await refreshSourceControl();
}

// ---------------------------------------------------------------------------
// Diff en Monaco DiffEditor (modal flotante)
// ---------------------------------------------------------------------------

let overlay: HTMLDivElement | null = null;
let diffEditor: monaco.editor.IDiffEditor | null = null;
let diffTitle: HTMLElement | null = null;
let origModel: monaco.editor.ITextModel | null = null;
let modModel: monaco.editor.ITextModel | null = null;

function ensureOverlay(): void {
  if (overlay) return;

  overlay = document.createElement("div");
  overlay.id = "sc-diff-overlay";
  overlay.classList.add("hidden");

  const box = document.createElement("div");
  box.className = "sc-diff-box";

  const head = document.createElement("div");
  head.className = "sc-diff-head";
  diffTitle = document.createElement("span");
  diffTitle.textContent = "diff";
  const close = document.createElement("button");
  close.textContent = "✕";
  close.title = "Cerrar (Esc)";
  close.addEventListener("click", hideDiff);
  head.append(diffTitle, close);

  const body = document.createElement("div");
  body.className = "sc-diff-body";

  box.append(head, body);
  overlay.appendChild(box);
  overlay.addEventListener("click", (e) => {
    if (e.target === overlay) hideDiff();
  });
  document.body.appendChild(overlay);

  diffEditor = monaco.editor.createDiffEditor(body, {
    automaticLayout: true,
    readOnly: true,
    originalEditable: false,
    renderSideBySide: true,
    minimap: { enabled: false },
  });
}

function hideDiff(): void {
  overlay?.classList.add("hidden");
  diffEditor?.setModel(null);
  origModel?.dispose();
  modModel?.dispose();
  origModel = null;
  modModel = null;
}

async function openDiff(change: GitChange): Promise<void> {
  const root = state.root;
  if (!root) return;
  ensureOverlay();

  // Original: texto en HEAD (vacío si es nuevo); Modificado: archivo actual
  // (vacío si fue borrado). readFile toma rutas relativas al vault, que es
  // justo el formato de las rutas de git_status.
  const [original, modified] = await Promise.all([
    change.status === "?" ? Promise.resolve("") : api.gitShowHead(root, change.path).catch(() => ""),
    change.status === "D" ? Promise.resolve("") : api.readFile(change.path).catch(() => ""),
  ]);

  origModel?.dispose();
  modModel?.dispose();
  const language = languageIdFor(change.path) ?? undefined;
  origModel = monaco.editor.createModel(original, language);
  modModel = monaco.editor.createModel(modified, language);
  diffEditor?.setModel({ original: origModel, modified: modModel });

  if (diffTitle) diffTitle.textContent = `${change.path} (HEAD ↔ trabajo)`;
  overlay?.classList.remove("hidden");
}

// ---------------------------------------------------------------------------
// Render
// ---------------------------------------------------------------------------

const STATUS_CLASS: Record<string, string> = {
  M: "st-M",
  D: "st-D",
  U: "st-U",
  A: "st-A",
  "?": "st-U",
  R: "st-R",
};

function render(): void {
  const body = document.getElementById("sc-body");
  if (!body) return;
  body.innerHTML = "";

  if (!state.root) {
    body.appendChild(emptyNote("Abre una carpeta para ver su control de código."));
    return;
  }
  if (lastError) {
    body.appendChild(emptyNote(lastError));
    return;
  }

  const staged = changes.filter((c) => c.staged);
  const unstaged = changes.filter((c) => !c.staged);

  if (!changes.length) {
    body.appendChild(emptyNote("Sin cambios. El árbol de trabajo está limpio."));
    return;
  }

  body.appendChild(group("CAMBIOS PREPARADOS", staged.length, staged, false));
  body.appendChild(group("CAMBIOS", unstaged.length, unstaged, true));
}

function emptyNote(text: string): HTMLElement {
  const el = document.createElement("div");
  el.className = "sc-empty";
  el.textContent = text;
  return el;
}

function group(title: string, count: number, items: GitChange[], showStage: boolean): HTMLElement {
  const wrap = document.createElement("div");
  wrap.className = "sc-group";

  const header = document.createElement("div");
  header.className = "sc-group-header";
  const label = document.createElement("span");
  label.textContent = title;
  const badge = document.createElement("span");
  badge.className = "count-badge";
  badge.textContent = String(count);
  header.append(label, badge);
  wrap.appendChild(header);

  for (const change of items) {
    const row = document.createElement("div");
    row.className = "sc-file";
    row.title = change.path;

    const st = document.createElement("span");
    st.className = `st ${STATUS_CLASS[change.status] ?? "st-M"}`;
    st.textContent = change.status;
    row.appendChild(st);

    const name = document.createElement("span");
    name.className = "nm";
    name.textContent = change.path;
    row.appendChild(name);

    const actions = document.createElement("span");
    actions.className = "act";
    const btn = document.createElement("button");
    btn.textContent = showStage ? "+" : "−";
    btn.title = showStage ? "Preparar (git add)" : "Sacar del índice (git reset)";
    btn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      void stage(change.path, !showStage);
    });
    actions.appendChild(btn);
    row.appendChild(actions);

    row.addEventListener("click", () => void openDiff(change));
    wrap.appendChild(row);
  }
  return wrap;
}

// ---------------------------------------------------------------------------
// Init
// ---------------------------------------------------------------------------

let input: HTMLInputElement | null = null;

export function initSourceControl(): void {
  input = document.getElementById("sc-message") as HTMLInputElement | null;
  const btn = document.getElementById("sc-commit-btn");

  btn?.addEventListener("click", () => void commit(input?.value ?? ""));
  input?.addEventListener("keydown", (e) => {
    if (e.key === "Enter") void commit(input?.value ?? "");
  });

  window.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && overlay && !overlay.classList.contains("hidden")) hideDiff();
  });

  // El watcher del vault emite "vault-changed" con cada cambio en disco.
  void listen("vault-changed", () => void refreshSourceControl());

  void refreshSourceControl();
}
