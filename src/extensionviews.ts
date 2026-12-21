// Sección "EXTENSIONES" del sidebar: views/viewsContainers contribuidos por
// las extensiones activas del extension host (el aporte más común del scan
// Open VSX: 376/326 extensiones lo declaran).
//
// Flujo:
//  - El host notifica `ext-views` (view_registered / views_registered /
//    tree_changed) y creamos o refrescamos las secciones del sidebar.
//  - Views tipo tree: al expandir un nodo pedimos provideTree { viewId,
//    element } vía el request genérico (element null/omitido = raíz); los
//    items con command se ejecutan con api.extCommand(command).
//  - Views tipo webview: iframe con sandbox="allow-scripts" y srcdoc = html
//    que envía el host (`ext-webview` con html); los mensajes del iframe van
//    marcados con { __obsidiumExt: true, viewId, msg } →
//    webviewPostMessageToExt. Los mensajes en sentido inverso
//    (webview.postMessage de la extensión → `ext-webview` con msg) se
//    reenvían al iframe tal cual.
import { listen } from "@tauri-apps/api/event";
import { api } from "./api";

export interface ExtViewHooks {
  log?: (line: string) => void;
}

// Representación plana del TreeItem que devuelve provideTree (host.mjs).
interface TreeItemJson {
  id: string | null;
  label: string;
  description: string | null;
  tooltip: string | null;
  collapsibleState: number;
  command: string | null;
  contextValue: string | null;
}

// Nodo del árbol con su ruta jerárquica como clave estable ("", "/0", "/0/1"…).
interface ExtNode {
  key: string;
  item: TreeItemJson;
  expandable: boolean;
  loaded: boolean;
  children: ExtNode[];
}

interface ViewState {
  id: string;
  container: string | null;
  name: string;
  kind: "tree" | "webview";
  expanded: Set<string>;
  nodes: Map<string, ExtNode>;
  roots: ExtNode[];
  rootsLoaded: boolean;
  html: string | null;
}

const containers = new Map<string, { title: string; location: string }>();
const views = new Map<string, ViewState>();
const collapsedContainers = new Set<string>();
let hooks: ExtViewHooks = {};

function log(line: string) {
  try {
    hooks.log?.(line);
  } catch {
    /* el canal de salida puede no estar listo */
  }
}

// ---------------------------------------------------------------------------
// Entrada: eventos del backend
// ---------------------------------------------------------------------------

export function initExtensionViews(h: ExtViewHooks = {}): void {
  hooks = h;
  void listen<Record<string, unknown>>("ext-views", (ev) => {
    try {
      handleExtViews(ev.payload ?? {});
    } catch (e) {
      log(`⚠ error procesando ext-views: ${e}`);
    }
  });
  void listen<Record<string, unknown>>("ext-webview", (ev) => {
    try {
      handleExtWebview(ev.payload ?? {});
    } catch (e) {
      log(`⚠ error procesando ext-webview: ${e}`);
    }
  });
  window.addEventListener("message", onIframeMessage);
}

interface ContainerJson {
  id?: unknown;
  title?: unknown;
  location?: unknown;
}

interface ViewJson {
  id?: unknown;
  name?: unknown;
  container?: unknown;
  kind?: unknown;
}

function handleExtViews(p: Record<string, unknown>) {
  if (Array.isArray(p.containers) || Array.isArray(p.views)) {
    // views_registered: contenedores + vistas del manifiesto.
    for (const c of (p.containers ?? []) as ContainerJson[]) {
      if (typeof c.id === "string") {
        containers.set(c.id, {
          title: typeof c.title === "string" && c.title ? c.title : c.id,
          location: typeof c.location === "string" ? c.location : "sidebar",
        });
      }
    }
    for (const v of (p.views ?? []) as ViewJson[]) {
      if (typeof v.id !== "string") continue;
      upsertView(v.id, {
        name: typeof v.name === "string" && v.name ? v.name : v.id,
        container: typeof v.container === "string" ? v.container : null,
        kind: v.kind === "webview" ? "webview" : "tree",
      });
    }
    log(`extensiones: ${containers.size} contenedor(es), ${views.size} vista(s) registradas`);
    void refreshAllTrees();
  } else if (typeof p.viewId === "string") {
    if (typeof p.name === "string") {
      // view_registered (createTreeView): puede llegar antes del manifiesto.
      upsertView(p.viewId, { name: p.name });
      render();
    } else {
      // tree_changed: refresco del proveedor (onDidChangeTreeData.fire()).
      void refreshTree(p.viewId);
    }
  }
}

function upsertView(
  viewId: string,
  patch: { name?: string; container?: string | null; kind?: "tree" | "webview" }
): ViewState {
  let st = views.get(viewId);
  if (!st) {
    st = {
      id: viewId,
      container: null,
      name: viewId,
      kind: "tree",
      expanded: new Set(),
      nodes: new Map(),
      roots: [],
      rootsLoaded: false,
      html: null,
    };
    views.set(viewId, st);
  }
  if (patch.name !== undefined) st.name = patch.name;
  if (patch.container !== undefined) st.container = patch.container;
  if (patch.kind !== undefined) st.kind = patch.kind;
  return st;
}

// ---------------------------------------------------------------------------
// Datos: provideTree vía el request genérico
// ---------------------------------------------------------------------------

async function fetchTree(viewId: string, element: TreeItemJson | null): Promise<TreeItemJson[]> {
  const params: Record<string, unknown> = { viewId };
  if (element) params.element = element;
  const res: unknown = await api.extRequest("provideTree", params);
  return Array.isArray(res) ? (res as TreeItemJson[]) : [];
}

function makeNode(st: ViewState, parentKey: string, i: number, item: TreeItemJson): ExtNode {
  const key = `${parentKey}/${i}`;
  const node: ExtNode = {
    key,
    item,
    expandable: (item.collapsibleState ?? 0) > 0,
    loaded: false,
    children: [],
  };
  st.nodes.set(key, node);
  return node;
}

async function ensureRoots(viewId: string, st: ViewState): Promise<void> {
  if (st.rootsLoaded) return;
  st.rootsLoaded = true; // evita peticiones concurrentes duplicadas
  const items = await fetchTree(viewId, null);
  if (views.get(viewId) !== st) return; // la vista se recreó entretanto
  st.roots = items.map((it, i) => makeNode(st, "", i, it));
}

async function loadChildren(viewId: string, st: ViewState, node: ExtNode): Promise<void> {
  const items = await fetchTree(viewId, node.item);
  if (views.get(viewId) !== st) return;
  node.children = items.map((it, i) => makeNode(st, node.key, i, it));
  node.loaded = true;
  render();
}

// Invalida las cargas y vuelve a pedir las raíces; los nodos expandidos se
// re-piden al renderizarse.
async function refreshTree(viewId: string): Promise<void> {
  const st = views.get(viewId);
  if (!st || st.kind !== "tree") return;
  st.rootsLoaded = false;
  st.roots = [];
  for (const node of st.nodes.values()) {
    node.loaded = false;
    node.children = [];
  }
  await ensureRoots(viewId, st);
  render();
}

function refreshAllTrees(): void {
  for (const id of views.keys()) void refreshTree(id);
}

function toggleNode(viewId: string, st: ViewState, node: ExtNode): void {
  if (st.expanded.has(node.key)) {
    st.expanded.delete(node.key);
    render();
    return;
  }
  st.expanded.add(node.key);
  if (!node.loaded) void loadChildren(viewId, st, node);
  else render();
}

// ---------------------------------------------------------------------------
// Render
// ---------------------------------------------------------------------------

function render(): void {
  const host = document.getElementById("ext-views");
  if (!host) return;
  host.classList.toggle("hidden", views.size === 0);
  host.innerHTML = "";
  if (views.size === 0) return;

  // Agrupa las vistas por viewsContainer; las que aún no declararon
  // contenedor van a una sección "EXTENSIONES" genérica.
  const groups = new Map<string, { title: string; views: ViewState[] }>();
  for (const [id, c] of containers) groups.set(id, { title: c.title, views: [] });
  const orphans: ViewState[] = [];
  for (const st of views.values()) {
    const group = st.container ? groups.get(st.container) : undefined;
    if (group) group.views.push(st);
    else orphans.push(st);
  }
  if (orphans.length) groups.set("__obsidiumOther", { title: "EXTENSIONES", views: orphans });

  for (const [cid, group] of groups) {
    if (!group.views.length) continue;
    const section = document.createElement("div");
    section.className = "ext-container";
    if (collapsedContainers.has(cid)) section.classList.add("ext-collapsed");

    const header = document.createElement("div");
    header.className = "ext-container-header";
    const chev = document.createElement("span");
    chev.className = "chev";
    chev.textContent = "▶";
    const title = document.createElement("span");
    title.textContent = group.title;
    header.append(chev, title);
    header.addEventListener("click", () => {
      if (collapsedContainers.has(cid)) collapsedContainers.delete(cid);
      else collapsedContainers.add(cid);
      render();
    });
    section.appendChild(header);

    const body = document.createElement("div");
    body.className = "ext-container-body";
    for (const st of group.views) body.appendChild(renderView(st));
    section.appendChild(body);
    host.appendChild(section);
  }
}

function renderView(st: ViewState): HTMLElement {
  const wrap = document.createElement("div");
  wrap.className = "ext-view";
  const name = document.createElement("div");
  name.className = "ext-view-name";
  name.textContent = st.name;
  wrap.appendChild(name);

  if (st.kind === "webview") {
    const frame = document.createElement("iframe");
    frame.className = "ext-webview-frame";
    frame.setAttribute("sandbox", "allow-scripts");
    frame.dataset.extView = st.id;
    if (st.html != null) frame.srcdoc = st.html;
    else void requestWebviewHtml(st.id);
    wrap.appendChild(frame);
    return wrap;
  }

  const list = document.createElement("div");
  list.className = "ext-tree";
  void ensureRoots(st.id, st)
    .catch((e) => log(`⚠ provideTree(${st.id}): ${e}`))
    .finally(() => {
      // Si la sección sigue en el DOM tras llegar las raíces, repintamos.
      if (list.isConnected) render();
    });
  for (const node of st.roots) renderNode(st, node, 0, list);
  wrap.appendChild(list);
  return wrap;
}

async function requestWebviewHtml(viewId: string): Promise<void> {
  const res = (await api.extRequest("provideWebview", { viewId })) as
    | { html?: string | null }
    | null;
  const html = res?.html ?? null;
  const st = views.get(viewId);
  if (html && st && st.html == null) {
    st.html = html;
    const frame = document.querySelector<HTMLIFrameElement>(`iframe[data-ext-view="${viewId}"]`);
    if (frame) frame.srcdoc = html;
  }
}

function renderNode(st: ViewState, node: ExtNode, depth: number, list: HTMLElement): void {
  const row = document.createElement("div");
  row.className = "ext-row";
  if (st.expanded.has(node.key)) row.classList.add("open");
  row.style.paddingLeft = `${8 + depth * 14}px`;

  const chev = document.createElement("span");
  chev.className = "chev";
  chev.textContent = "▶";
  if (!node.expandable) chev.style.visibility = "hidden";
  row.appendChild(chev);

  const label = document.createElement("span");
  label.className = "lbl";
  label.textContent = node.item.label ?? "";
  label.title = node.item.tooltip ?? "";
  row.appendChild(label);

  if (node.item.description) {
    const desc = document.createElement("span");
    desc.className = "desc";
    desc.textContent = node.item.description;
    row.appendChild(desc);
  }
  if (node.item.command) {
    const badge = document.createElement("span");
    badge.className = "cmd-badge";
    badge.textContent = "⚡";
    badge.title = `Ejecuta el comando: ${node.item.command}`;
    row.appendChild(badge);
  }

  row.addEventListener("click", () => {
    if (node.expandable) toggleNode(st.id, st, node);
    else if (node.item.command) void api.extCommand(node.item.command);
  });
  list.appendChild(row);

  if (st.expanded.has(node.key)) {
    if (!node.loaded) void loadChildren(st.id, st, node);
    else for (const child of node.children) renderNode(st, child, depth + 1, list);
  }
}

// ---------------------------------------------------------------------------
// Webviews: html entrante, mensajes bidireccionales
// ---------------------------------------------------------------------------

function handleExtWebview(p: Record<string, unknown>): void {
  const viewId = typeof p.viewId === "string" ? p.viewId : null;
  if (!viewId) return;
  if (typeof p.html === "string") {
    const st = views.get(viewId);
    if (st) st.html = p.html;
    const frame = document.querySelector<HTMLIFrameElement>(`iframe[data-ext-view="${viewId}"]`);
    if (frame) frame.srcdoc = p.html;
    else if (st) render();
  } else if ("msg" in p) {
    // La extensión llamó a webview.postMessage(msg): lo reenviamos al iframe.
    const frame = document.querySelector<HTMLIFrameElement>(`iframe[data-ext-view="${viewId}"]`);
    frame?.contentWindow?.postMessage({ extFromHost: p.msg }, "*");
  }
}

// Mensajes desde los iframes de las extensiones: marcador
// { __obsidiumExt: true, viewId, msg } → webviewPostMessageToExt.
function onIframeMessage(ev: MessageEvent): void {
  const d = ev.data as { __obsidiumExt?: unknown; viewId?: unknown; msg?: unknown } | null;
  if (!d || d.__obsidiumExt !== true || typeof d.viewId !== "string") return;
  void api.extRequest("webviewPostMessageToExt", { viewId: d.viewId, msg: d.msg });
}
