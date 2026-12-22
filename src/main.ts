import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import type { LspServerStatus, Settings } from "./api";
import { basename, findFile, setIndex, state } from "./state";
import { EditorManager, toRelPath } from "./editor";
import { renderTree, revealPath, expandedDirsList, expandDirsAll } from "./tree";
import type { TreeHooks } from "./tree";
import { initSearchPanel } from "./search";
import { GraphView } from "./graph";
import { initQuickOpen } from "./quickopen";
import { icons } from "./icons";
import { initBottomPanel, togglePanel, logOutput } from "./bottompanel";
import { initExtensionViews } from "./extensionviews";
import { initGrammarBridge } from "./grammars";
import { initMarkdownModes, syncMarkdownMode, getMarkdownModes, setMarkdownModeFor } from "./markdownmodes";
import { saveSession, loadSession } from "./session";
import { initWelcomeTab, syncWelcomeTab, pushRecent } from "./welcometab";
import { initExtensionsView, installExtension, refreshExtensionsView } from "./extensionsview";
import { initSourceControl, refreshSourceControl } from "./sourcecontrol";

// ---------------------------------------------------------------------------
// Referencias del DOM
// ---------------------------------------------------------------------------

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;

// ---------------------------------------------------------------------------
// Módulos de la app
// ---------------------------------------------------------------------------

const editor = new EditorManager($("editor-host"), {  onActiveChanged: () => {
    renderBreadcrumbs(editor.active);
    syncMarkdownMode(editor.active);
    syncWelcomeTab(editor.tabs.length);
    renderStatus();
    saveEditorSession();
  },
  onDirtyChanged: () => renderStatus(),
});

/** Snapshot completo de sesión → debounce en settings.json. */
function saveEditorSession(): void {
  if (!state.root) return;
  const md = getMarkdownModes();
  saveSession({
    tabs: editor.snapshotSession(),
    active: editor.active,
    split: editor.snapshotSession().some((t) => t.col === 2),
    markdownModes: md,
    expandedDirs: treeExpandedDirs(),
    sidebarView: currentSidebarView,
    bottomPanel: document.getElementById("bottom-panel")?.classList.contains("hidden") === false,
  });
}

const treeHooks: TreeHooks = {
  openFile: (path) => void editor.openFile(path),
  getActive: () => editor.active,
  refreshIndex: async () => {
    if (!state.root) return;
    setIndex(await api.index());
    renderTree(treeHooks);
    renderStatus();
  },
};

const searchPanel = initSearchPanel({
  openFile: (path, line) => void editor.openFile(path, line),
});

const graph = new GraphView($("graph-canvas"), {
  open: (path) => {
    graph.hide();
    void editor.openFile(path);
  },
  close: () => graph.hide(),
});

// Panel inferior estilo VSCode (Problemas / Output)
initBottomPanel({
  openFile: (path, line) => void editor.openFile(path, line),
});

initQuickOpen({
  openFile: (path) => void editor.openFile(path),
  commands: () => [
    { id: "open-folder", title: "Abrir carpeta…", run: () => void openFolderDialog() },
    { id: "notes-vault", title: "Ir al vault de notas", run: () => void openNotesVault() },
    { id: "new-note", title: "Nueva nota", run: () => void newNote() },
    {
      id: "search",
      title: "Buscar en el vault (Ctrl+Shift+F)",
      run: () => document.querySelector<HTMLElement>('.ab-btn[data-view="search"]')?.click(),
    },
    { id: "graph", title: "Grafo del vault", run: () => state.index && graph.show(state.index.graph) },
    { id: "save", title: "Guardar (Ctrl+S)", run: () => void editor.saveActive() },
    { id: "split", title: "Dividir editor", run: () => { editor.toggleSplit(); updateSplitButton(); } },
    { id: "problems", title: "Mostrar problemas (Ctrl+J)", run: () => togglePanel(true) },
    { id: "output", title: "Mostrar output", run: () => togglePanel(true) },
    { id: "ext-install", title: "Instalar extensión (.vsix)…", run: () => void installExtension() },
    { id: "ext-list", title: "Extensiones instaladas", run: () => void listExtensions() },
    {
      id: "reload",
      title: "Recargar índice del vault",
      run: () => {
        void (async () => {
          if (!state.root) return;
          setIndex(await api.index());
          renderTree(treeHooks);
        })();
      },
    },
  ],
});

// ---------------------------------------------------------------------------
// Iconos de la barra de actividad
// ---------------------------------------------------------------------------

for (const btn of document.querySelectorAll<HTMLElement>(".ab-btn")) {
  const view = btn.dataset.view;
  if (view && icons[view]) btn.innerHTML = icons[view];
}

document.querySelectorAll<HTMLElement>(".ab-btn").forEach((btn) => {
  btn.addEventListener("click", () => {
    const view = btn.dataset.view!;
    if (view === "graph") {
      if (state.index) graph.show(state.index.graph);
      return;
    }
    if (view === "notes") return; // tiene su propio listener
    // Alterna vistas del sidebar (explorador / búsqueda / extensiones / git)
    const isActive = btn.classList.contains("active");
    document.querySelectorAll<HTMLElement>(".ab-btn").forEach((b) => {
      if (b.dataset.view !== "graph") b.classList.remove("active");
    });
    for (const id of ["view-explorer", "view-search", "view-extensions", "view-sourcecontrol"]) {
      $(id).classList.add("hidden");
    }
    if (isActive) {
      // Se pulsó sobre la vista ya activa: colapsamos el sidebar
      $("sidebar").style.display = "none";
      return;
    }
    $("sidebar").style.display = "";
    $("sidebar").style.removeProperty("width");
    btn.classList.add("active");
    currentSidebarView = view;
    if (view === "explorer") {
      $("view-explorer").classList.remove("hidden");
    } else if (view === "search") {
      $("view-search").classList.remove("hidden");
      searchPanel.focus();
    } else if (view === "extensions") {
      $("view-extensions").classList.remove("hidden");
      void refreshExtensionsView();
    } else if (view === "sourcecontrol") {
      $("view-sourcecontrol").classList.remove("hidden");
      void refreshSourceControl();
    }
  });
});

// ---------------------------------------------------------------------------
// Settings en memoria (se persisten via save_settings)
// ---------------------------------------------------------------------------

let settings: Settings = { lastVault: null, notesVault: null };
let lspServers: LspServerStatus[] = [];
let realHost: { running: boolean; extensions: string[] } | null = null;

async function refreshLspStatus() {
  try {
    lspServers = await api.lspStatus();
  } catch {
    lspServers = [];
  }
  try {
    realHost = await api.extRealStatus();
  } catch {
    realHost = null;
  }
  renderStatus();
}

// ---------------------------------------------------------------------------
// Acciones globales
// ---------------------------------------------------------------------------

async function openFolderDialog() {
  const path = await api.pickVault();
  if (path) await openVaultPath(path);
}

async function openNotesVault() {
  if (settings.notesVault) {
    await openVaultPath(settings.notesVault);
    return;
  }
  const path = await api.pickVault();
  if (!path) return;
  settings.notesVault = path;
  await openVaultPath(path);
}

async function listExtensions() {
  const st = await api.extRealStatus();
  const lines = [
    `Extension host real: ${st?.running ? "corriendo" : "detenido"}`,
    st?.entry ? `Bundle: ${st.entry}` : "",
    "",
    "Escaneadas/activadas por el host:",
    st?.extensions.length ? "  " + st.extensions.join("\n  ") : "  (ninguna)",
    "",
    "Instaladas en disco:",
    st?.installed.length
      ? "  " + st.installed.map((i) => i.folder).join("\n  ")
      : "  (ninguna)",
  ].filter(Boolean);
  alert(lines.join("\n"));
}

async function newNote() {  const name = prompt("Nombre de la nota (sin .md):");
  if (!name?.trim()) return;
  const path = `${name.trim()}.md`;
  try {
    await api.createFile(path, `# ${name.trim()}\n\n`);
    const index = await api.index();
    setIndex(index);
    renderTree(treeHooks);
    await editor.openFile(path);
  } catch (e) {
    alert(`No se pudo crear la nota: ${e}`);
  }
}

// ☆ Fija (o quita) la carpeta actual como vault de notas.
$("btn-pin-vault").addEventListener("click", () => {
  if (!state.root) return;
  settings.notesVault = settings.notesVault === state.root ? null : state.root;
  void api.saveSettings(settings);
  updateVaultButtons();
});

function updateVaultButtons() {
  const isVault = !!state.root && state.root === settings.notesVault;
  const pin = $("btn-pin-vault");
  pin.textContent = isVault ? "★" : "☆";
  pin.title = isVault
    ? "Quitar el vault de notas fijado"
    : "Fijar esta carpeta como vault de notas";
  const name = $("vault-name");
  name.textContent = state.root
    ? basename(state.root).toUpperCase() + (isVault ? " ★" : "")
    : "EXPLORADOR";
}

// Botón "Vault de notas": abre la carpeta fijada; si no hay ninguna, la pide.
document
  .querySelector<HTMLElement>('.ab-btn[data-view="notes"]')
  ?.addEventListener("click", () => void openNotesVault());

$("btn-new-note").addEventListener("click", () => void newNote());

$("graph-close").addEventListener("click", () => graph.hide());

// ---------------------------------------------------------------------------
// Split view del editor
// ---------------------------------------------------------------------------

function updateSplitButton() {
  $("btn-split").classList.toggle("active", editor.isSplit());
}
$("btn-split").addEventListener("click", () => {
  editor.toggleSplit();
  updateSplitButton();
  saveEditorSession();
});

// ---------------------------------------------------------------------------
// Menú nativo (barra Archivo/Editar/Ver… de src-tauri/src/menu.rs)
// ---------------------------------------------------------------------------

/** Activa una vista del sidebar como si se pulsara su botón (sin colapsar). */
function showSidebarView(view: string): void {
  const btn = document.querySelector<HTMLElement>(
    `.ab-btn[data-view="${view}"]:not([data-view="graph"])`
  );
  if (btn && !btn.classList.contains("active")) btn.click();
}

/** Conecta los eventos que emite el menú nativo con las acciones del frontend. */
function initMenuEvents(): void {
  void listen("menu-open-folder", () => void openFolderDialog());
  void listen("menu-new-note", () => void newNote());
  void listen("menu-save", () => void editor.saveActive());
  void listen("menu-view-explorer", () => showSidebarView("explorer"));
  void listen("menu-view-search", () => {
    showSidebarView("search");
    searchPanel.focus();
  });
  void listen("menu-view-extensions", () => showSidebarView("extensions"));
  void listen("menu-view-sourcecontrol", () => showSidebarView("sourcecontrol"));
  void listen("menu-view-terminal", () => togglePanel());
  void listen("menu-graph", () => {
    if (state.index) graph.show(state.index.graph);
  });
  void listen("menu-about", () =>
    alert(
      "Obsidium\n\n" +
        "Editor de código ligero estilo VSCode/Zed, escrito en Rust.\n" +
        "Con extras para notas Markdown al estilo Obsidian."
    )
  );
}

window.addEventListener("keydown", (e) => {
  const mod = e.ctrlKey || e.metaKey;
  if (e.key === "Escape" && !$("graph-overlay").classList.contains("hidden")) {
    graph.hide();
  }
  // Ctrl+J: panel inferior (Problemas / Output)
  if (mod && !e.shiftKey && e.key.toLowerCase() === "j") {
    e.preventDefault();
    togglePanel();
  }
  if (mod && e.shiftKey && e.key.toLowerCase() === "f") {
    e.preventDefault();
    // activa la vista de búsqueda
    const btn = document.querySelector<HTMLElement>('.ab-btn[data-view="search"]');
    if (btn && !btn.classList.contains("active")) btn.click();
    searchPanel.focus();
  }
  if (mod && e.key.toLowerCase() === "s") {
    e.preventDefault();
    void editor.saveActive();
  }
});

// ---------------------------------------------------------------------------
// Ciclo de vida del vault
// ---------------------------------------------------------------------------

export async function openVaultPath(path: string) {
  const res = await api.openVault(path);
  state.root = res.root;
  setIndex(res.index);

  // La pestaña Bienvenido se gestiona con syncWelcomeTab (nº de tabs abiertos);
  // #app ya no se oculta al arrancar (está visible desde el HTML).
  $("vault-name").textContent = basename(res.root).toUpperCase();

  renderTree(treeHooks);
  renderBreadcrumbs(editor.active);
  renderStatus();
  settings.lastVault = path;
  // Historial de recientes para la pestaña Bienvenido
  settings.recent = [path, ...(settings.recent ?? []).filter((r) => r !== path)].slice(0, 10);
  await api.saveSettings(settings);
  void api.extRealStart(path); // extension host REAL de VSCode (opción A)
  void refreshSourceControl(); // estado git de la carpeta recién abierta
  updateVaultButtons();
}

function renderBreadcrumbs(path: string | null) {
  const el = $("breadcrumbs");
  if (!el) return;
  el.innerHTML = "";
  if (!path || !state.root) return;
  const parts = path.split("/");
  parts.forEach((part, i) => {
    const isLast = i === parts.length - 1;
    const span = document.createElement("span");
    span.className = "bc";
    span.textContent = part;
    if (!isLast) {
      span.addEventListener("click", () => {
        revealPath(parts.slice(0, i + 1).join("/"));
        renderTree(treeHooks);
      });
    }
    el.appendChild(span);
    if (!isLast) {
      const sep = document.createElement("span");
      sep.className = "sep";
      sep.textContent = "›";
      el.appendChild(sep);
    }
  });
}

function treeExpandedDirs(): string[] {
  return expandedDirsList();
}

/** Vista activa del sidebar (explorador/búsqueda/extensiones/source control). */
let currentSidebarView: string | null = "explorer";

function renderStatus() {
  const left = $("status-left");
  const right = $("status-right");
  const noteCount = state.index?.files.filter((f) => f.isMd).length ?? 0;
  const linkCount = state.index?.links.length ?? 0;
  const parts = [
    state.root ? basename(state.root) : "sin carpeta",
    `${noteCount} notas · ${linkCount} enlaces`,
    `LSP ${lspServers.filter((s) => s.running).length}/${lspServers.length}`,
    realHost?.running ? "ext host real ✓" : "",
  ].filter(Boolean);
  left.textContent = parts.join("  ·  ");
  right.textContent = editor.active
    ? `${basename(editor.active)}${editor.tabs.find((t) => t.path === editor.active)?.dirty ? "  ● sin guardar" : ""}`
    : "listo";
}

// ---------------------------------------------------------------------------
// Arranque + vigilante de cambios
// ---------------------------------------------------------------------------

async function init() {
  // Errores JS no capturados también aparecen en el canal Output
  window.addEventListener("error", (e) => logOutput(`⚠ ${e.message}`));
  void refreshLspStatus();
  // APIs de extensiones: mensajes/quickpick/inputbox y temas
  void listen<Record<string, unknown>>("ext-ui", (ev) => handleExtUi(ev.payload));
  // Cada módulo se inicializa aislado: un fallo puntual (p. ej. un elemento del
  // DOM que falta o una API no disponible) no tumba el arranque entero.
  const guarded = (name: string, step: () => void) => {
    try {
      step();
    } catch (e) {
      console.error(`[init] ${name} falló:`, e);
      logOutput(`⚠ init ${name}: ${e}`);
    }
  };
  guarded("extensionviews", () => initExtensionViews({ log: logOutput }));
  guarded("markdownmodes", () =>
    initMarkdownModes({
      getActive: () => editor.active,
      openFile: (path) => void editor.openFile(path),
    })
  );
  // Vista EXTENSIONS (lista instaladas, .vsix y Open VSX)
  guarded("extensionsview", () => initExtensionsView());
  // Vista SOURCE CONTROL (git status/stage/commit + diff Monaco)
  guarded("sourcecontrol", () => initSourceControl());
  // Gramáticas TextMate contribuidas por extensiones (resaltado extra)
  guarded("grammars", () => void initGrammarBridge());
  // Pestaña Bienvenido (dentro del editor, estilo VSCode/Antigravity)
  guarded("welcometab", () =>
    initWelcomeTab({
      openFolder: () => void openFolderDialog(),
      openNotes: () => void openNotesVault(),
      newNote: () => void newNote(),
      graph: () => state.index && graph.show(state.index.graph),
      installExt: () => void installExtension(),
      openRecent: (p) => void openVaultPath(p),
    })
  );
  guarded("welcometab-sync", () => syncWelcomeTab(0)); // hasta que se abra un vault con tabs
  guarded("menu-events", () => initMenuEvents());
  guarded("ext-theme", () =>
    listen<{ name: string; colors: Record<string, string> }>("ext-theme", (ev) =>
      applyExtTheme(ev.payload)
    )
  );
  // Las extensiones abren documentos y aplican WorkspaceEdits:
  guarded("ext-open-document", () =>
    listen<{ path: string; text?: string }>("ext-open-document", (ev) => {
      const rel = toRelPath(ev.payload.path);
      if (rel) void editor.openFile(rel);
    })
  );
  guarded("ext-workspace-edit", () =>
    listen<{ edits: Array<{ path: string; range: { start: { line: number; character: number }; end: { line: number; character: number } }; newText: string }> }>(
      "ext-workspace-edit",
      (ev) => void editor.applyWorkspaceEdits(ev.payload.edits ?? [])
    )
  );
  try {
    // settings.json: lastVault/notesVault/recientes (la sesión va aparte en
    // loadSession). Sin esto el vault no se reabre al arrancar.
    try {
      settings = await api.getSettings();
      updateVaultButtons();
    } catch {
      /* settings nuevas o corruptas */
    }
    const sess = await loadSession();
    if (settings.lastVault) {
      await openVaultPath(settings.lastVault);

      // Restauración de sesión estilo VSCode: tabs, split, modos, árbol…
      const tabs = sess.tabs ?? [];
      if (sess.split && tabs.some((t) => t.col === 2)) {
        const btn = document.querySelector<HTMLElement>("#btn-split");
        btn?.click(); // abre el split
      }
      for (const t of tabs) {
        if (!findFile(t.path)) continue; // borrado desde la última sesión
        if (sess.split && t.col === 2 && !editor.snapshotSession().some((x) => x.col === 2)) continue;
        await editor.openFileIn(t.path, sess.split ? t.col : 1);
      }
      if (sess.active && findFile(sess.active)) await editor.openFile(sess.active);
      for (const [p, m] of Object.entries(sess.markdownModes ?? {})) {
        setMarkdownModeFor(p, m);
      }
      syncMarkdownMode(editor.active);
      expandDirsAll(sess.expandedDirs ?? []);
      renderTree(treeHooks);
      if (sess.sidebarView && sess.sidebarView !== "explorer") {
        document
          .querySelector<HTMLElement>(`.ab-btn[data-view="${sess.sidebarView}"]:not([data-view="graph"])`)
          ?.click();
      }
      if (sess.bottomPanel) togglePanel(true);
      saveEditorSession();
      return;
    }
  } catch {
    // settings corruptas o carpeta que ya no existe: mostramos bienvenida
  }
}

// Guardado periódico liviano: cubre toggles (split, modos, panel) sin tocar
// cada módulo.
setInterval(() => {
  if (state.root) saveEditorSession();
}, 4000);

void init();

// ---------------------------------------------------------------------------
// APIs de extensiones: mensajes, quick pick, input box y temas
// ---------------------------------------------------------------------------

/** Traduce los colores del tema de la extensión a nuestras CSS variables. */
const THEME_VAR_MAP: Record<string, string> = {
  "editor.background": "--bg",
  "sideBar.background": "--bg-alt",
  "activityBar.background": "--bg-panel",
  "statusBar.background": "--accent",
  "statusBar.noFolderBackground": "--accent",
  "focusBorder": "--accent2",
  "list.activeSelectionBackground": "--list-active",
};

function applyExtTheme(theme: { name?: string; colors?: Record<string, string> }) {
  const colors = theme.colors ?? {};
  let applied = 0;
  for (const [key, cssVar] of Object.entries(THEME_VAR_MAP)) {
    const value = colors[key];
    if (value) {
      document.documentElement.style.setProperty(cssVar, value);
      applied++;
    }
  }
  if (applied > 0) {
    logOutput(`🎨 Tema "${theme.name ?? "sin nombre"}" aplicado (${applied} colores)`);
  }
}

function pickIndex(title: string, items: unknown[]): number | undefined {
  const list = items
    .map((it, i) => {
      const label =
        typeof it === "string" ? it : (it as { label?: string })?.label ?? JSON.stringify(it);
      return `${i}) ${label}`;
    })
    .join("\n");
  const raw = prompt(`${title}\n\n${list}`);
  if (raw == null) return undefined;
  const n = Number.parseInt(raw, 10);
  return Number.isInteger(n) && n >= 0 && n < items.length ? n : undefined;
}

/** Resuelve las UIs pendientes del extension host real (MVP: prompt/confirm). */
function handleExtUi(p: Record<string, unknown>) {
  const id = typeof p.id === "string" ? p.id : null;
  const message = typeof p.message === "string" ? p.message : undefined;

  // window_message sin items: solo informativo.
  if (message !== undefined && !Array.isArray(p.items)) {
    const kind = typeof p.kind === "string" ? p.kind : "info";
    const icon = kind === "error" ? "❌" : kind === "warning" ? "⚠️" : "ℹ️";
    logOutput(`${icon} [extensión] ${message}`);
    return;
  }

  if (!id) return;

  // Solo host real: la resolución va por exthost_real_resolve (shim eliminado).
  const resolve = (kind: string, picked?: number, value?: string) => {
    void api.extRealResolve(kind, id, picked, value);
  };

  if (Array.isArray(p.items) && message !== undefined) {
    // showInformationMessage(msg, items)
    const idx = pickIndex(`${message}`, p.items);
    resolve("message", idx);
    return;
  }

  if (Array.isArray(p.items)) {
    // showQuickPick
    const idx = pickIndex("Elige una opción:", p.items);
    resolve("quickpick", idx);
    return;
  }

  // showInputBox
  const placeholder = typeof p.placeholder === "string" ? p.placeholder : "Entrada:";
  const value = prompt(placeholder, typeof p.value === "string" ? p.value : "");
  resolve("inputbox", undefined, value ?? undefined);
}

// El backend emite `vault-changed` cuando el watcher detecta cambios en disco.
void listen<{ paths: string[] }>("vault-changed", async () => {
  if (!state.root) return;
  try {
    const index = await api.index();
    setIndex(index);
    renderTree(treeHooks);
    graph.update(index.graph);
    renderStatus();
  } catch {
    // el vault pudo eliminarse: ignoramos
  }
});

// Re-export para depuración en consola
declare global {
  interface Window {
    __obsidium: {
      editor: EditorManager;
    };
  }
}
window.__obsidium = { editor };
