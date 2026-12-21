import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import type { LspServerStatus, Settings } from "./api";
import { basename, setIndex, state } from "./state";
import { EditorManager } from "./editor";
import { renderTree, revealPath } from "./tree";
import type { TreeHooks } from "./tree";
import { initSearchPanel } from "./search";
import { GraphView } from "./graph";
import { initQuickOpen } from "./quickopen";
import { icons } from "./icons";

// ---------------------------------------------------------------------------
// Referencias del DOM
// ---------------------------------------------------------------------------

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;

// ---------------------------------------------------------------------------
// Módulos de la app
// ---------------------------------------------------------------------------

const editor = new EditorManager($("editor-host"), {
  onActiveChanged: () => {
    renderBreadcrumbs(editor.active);
    renderStatus();
  },
  onDirtyChanged: () => renderStatus(),
});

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
    // Alterna vistas del sidebar (explorador / búsqueda)
    const isActive = btn.classList.contains("active");
    document.querySelectorAll<HTMLElement>(".ab-btn").forEach((b) => {
      if (b.dataset.view !== "graph") b.classList.remove("active");
    });
    $("view-explorer").classList.add("hidden");
    $("view-search").classList.add("hidden");
    if (isActive) {
      // Se pulsó sobre la vista ya activa: colapsamos el sidebar
      $("sidebar").style.display = "none";
      return;
    }
    $("sidebar").style.display = "";
    $("sidebar").style.removeProperty("width");
    btn.classList.add("active");
    if (view === "explorer") {
      $("view-explorer").classList.remove("hidden");
    } else {
      $("view-search").classList.remove("hidden");
      searchPanel.focus();
    }
  });
});

// ---------------------------------------------------------------------------
// Settings en memoria (se persisten via save_settings)
// ---------------------------------------------------------------------------

let settings: Settings = { lastVault: null, notesVault: null };
let lspServers: LspServerStatus[] = [];

async function refreshLspStatus() {
  try {
    lspServers = await api.lspStatus();
  } catch {
    lspServers = [];
  }
  renderStatus();
}

// ---------------------------------------------------------------------------
// Acciones globales
// ---------------------------------------------------------------------------

$("btn-open-vault").addEventListener("click", () => void openFolderDialog());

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

async function installExtension() {
  const file = await api.pickFile();
  if (!file) return;
  try {
    const res = await api.extInstall(file);
    const loaded = await api.extLoad(String(res.path));
    if (!loaded) return;
    const rep = loaded.compatibility;
    const lines = [
      `✅ ${loaded.name} v${loaded.version} — activada`,
      loaded.commands.length ? `Comandos: ${loaded.commands.join(", ")}` : "Sin comandos",
      rep?.supported?.length ? `Soportado: ${rep.supported.join(", ")}` : "",
      rep?.unsupported?.length ? `⚠ Sin soporte aún: ${rep.unsupported.join(", ")}` : "",
    ].filter(Boolean);
    alert(lines.join("\n"));
  } catch (e) {
    alert(`No se pudo instalar: ${e}`);
  }
}

async function listExtensions() {
  const st = await api.extStatus();
  const lines = [
    `Runtime: ${st.runtime} ${st.runtimeAvailable ? "✓ disponible" : "✗ no disponible"}`,
    `Extension host: ${st.running ? "corriendo" : "detenido"}`,
    "",
    "Instaladas:",
    st.extensions.length ? "  " + st.extensions.join("\n  ") : "  (ninguna)",
  ];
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

window.addEventListener("keydown", (e) => {
  const mod = e.ctrlKey || e.metaKey;
  if (e.key === "Escape" && !$("graph-overlay").classList.contains("hidden")) {
    graph.hide();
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

  $("welcome").classList.add("hidden");
  $("app").classList.remove("hidden");
  $("vault-name").textContent = basename(res.root).toUpperCase();

  renderTree(treeHooks);
  renderBreadcrumbs(editor.active);
  renderStatus();
  settings.lastVault = path;
  await api.saveSettings(settings);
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

function renderStatus() {
  const left = $("status-left");
  const right = $("status-right");
  const noteCount = state.index?.files.filter((f) => f.isMd).length ?? 0;
  const linkCount = state.index?.links.length ?? 0;
  const parts = [
    state.root ? basename(state.root) : "sin carpeta",
    `${noteCount} notas · ${linkCount} enlaces`,
    `LSP ${lspServers.filter((s) => s.running).length}/${lspServers.length}`,
  ];
  left.textContent = parts.join("  ·  ");
  right.textContent = editor.active
    ? `${basename(editor.active)}${editor.tabs.find((t) => t.path === editor.active)?.dirty ? "  ● sin guardar" : ""}`
    : "listo";
}

// ---------------------------------------------------------------------------
// Arranque + vigilante de cambios
// ---------------------------------------------------------------------------

async function init() {
  void refreshLspStatus();
  try {
    settings = await api.getSettings();
    if (settings.lastVault) {
      await openVaultPath(settings.lastVault);
      return;
    }
  } catch {
    // settings corruptas o carpeta que ya no existe: mostramos bienvenida
  }
}

void init();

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
