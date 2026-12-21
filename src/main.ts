import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import { basename, setIndex, state } from "./state";
import { EditorManager } from "./editor";
import { renderTree } from "./tree";
import type { TreeHooks } from "./tree";
import { initRightPanel } from "./panel";
import type { RPMode } from "./panel";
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
    void rightPanel.refresh();
    renderStatus();
  },
  onDirtyChanged: () => renderStatus(),
});

const treeHooks: TreeHooks = {
  openFile: (path) => void editor.openFile(path),
  getActive: () => editor.active,
};

const rightPanel = initRightPanel({
  openFile: (path, line) => void editor.openFile(path, line),
  getActive: () => editor.active,
});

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
// Acciones globales
// ---------------------------------------------------------------------------

$("btn-open-vault").addEventListener("click", async () => {
  const path = await api.pickVault();
  if (path) await openVaultPath(path);
});

$("btn-new-note").addEventListener("click", async () => {
  const name = prompt("Nombre de la nota (sin .md):");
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
});

$("graph-close").addEventListener("click", () => graph.hide());

// Panel de vista previa: oculto por defecto, estilo VSCode.
function togglePanel() {
  const rp = $("rightpanel");
  const btn = $("btn-toggle-panel");
  rp.classList.toggle("hidden");
  btn.classList.toggle("on", !rp.classList.contains("hidden"));
  if (!rp.classList.contains("hidden")) void rightPanel.refresh();
}
$("btn-toggle-panel").addEventListener("click", togglePanel);

window.addEventListener("keydown", (e) => {
  const mod = e.ctrlKey || e.metaKey;
  if (e.key === "Escape" && !$("graph-overlay").classList.contains("hidden")) {
    graph.hide();
  }
  if (mod && e.shiftKey && e.key.toLowerCase() === "v") {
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

  $("welcome").classList.add("hidden");
  $("app").classList.remove("hidden");
  $("vault-name").textContent = basename(res.root).toUpperCase();

  renderTree(treeHooks);
  void rightPanel.refresh();
  renderStatus();
  await api.saveSettings({ lastVault: path });
}

function renderStatus() {
  const left = $("status-left");
  const right = $("status-right");
  const noteCount = state.index?.files.filter((f) => f.isMd).length ?? 0;
  const linkCount = state.index?.links.length ?? 0;
  const parts = [
    state.root ? basename(state.root) : "sin carpeta",
    `${noteCount} notas · ${linkCount} enlaces`,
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
  try {
    const settings = await api.getSettings();
    if (settings.lastVault) {
      await openVaultPath(settings.lastVault);
      return;
    }
  } catch {
    // settings corruptas o vault que ya no existe: mostramos bienvenida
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
    void rightPanel.refresh();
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
      rightPanel: { refresh: () => Promise<void>; setMode: (m: RPMode) => void };
    };
  }
}
window.__obsidium = { editor, rightPanel };
