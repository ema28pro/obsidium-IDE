// Obsidium Extension Host (fase 2b, MVP)
// ---------------------------------------
// Proceso Node.js lateral que ejecuta extensiones reales de VSCode (.vsix),
// igual que el "extension host" de VSCode pero sin Electron: la UI sigue
// siendo Rust/Tauri y este proceso solo existe mientras haya extensiones.
//
// Protocolo (JSON por líneas en stdin/stdout):
//   → {"id":1,"method":"load","params":{"path":"C:/.../extension"}}
//   ← {"id":1,"result":{...}}
//   ← {"method":"log","params":"..."}          (notificación)
//   ← {"method":"diagnostics","params":{...}}  (notificación)
//
// Métodos (requests con id, llamables desde Rust con request() genérico):
//   ping { extensionsDir? } · load { path } · openText/changeText { path, text }
//   provide { path, language, line, character }            → CompletionItem[]
//   provideFormatting { path, language, options?, range? }  → TextEdit[] planos
//   command { name, args? } · shutdown {}
//   resolveQuickPick { id, picked? } · resolveInputBox { id, value? }
//   resolveMessage { id, picked? }            (resuelven promesas pendientes de UI)
//   provideTree { viewId, element? }          → TreeItem[] planos (vista árbol)
//   provideWebview { viewId }                 → { viewId, html? } (vista webview)
//   webviewPostMessageToExt { viewId, msg }   → nº de listeners llamados
//
// Notificaciones (sin id):
//   log, diagnostics, provider_registered,
//   theme { name, colors, tokenColors? }                      (tema declarado)
//   ext-grammar { language, scopeName, content }              (gramática TextMate JSON)
//   ext-grammar-language { id, aliases?, extensions? }        (idioma declarado)
//   window_message { id?, kind, message, items }              (UI pendiente)
//   window_quickpick { id, items, placeHolder?, ... }         (UI pendiente)
//   window_inputbox { id, placeholder?, value?, ... }         (UI pendiente)
//   view_registered { viewId, name }                          (createTreeView)
//   views_registered { containers, views }                    (manifest contributes)
//   tree_changed { viewId }                    (onDidChangeTreeData.fire())
//   webview_html { viewId, html }              (webview.html = "...")
//   webview_message { viewId, msg }            (webview.postMessage(msg))
//
// Las UI "pendientes" (quickpick/inputbox/mensajes con items) van con un `id`
// (`uiN`): el host guarda el resolver en `pendingUi` y el frontend responde
// más tarde con resolveQuickPick/resolveInputBox/resolveMessage. Ver
// src-tauri/EXT-API-NOTES.md para firmas exactas.

import { createRequire } from "node:module";
import path from "node:path";
import * as fs from "node:fs";
import readline from "node:readline";

const require = createRequire(import.meta.url);

// --- Shim de la API vscode.* -------------------------------------------------
// En lugar de parchear Module._load (API interna poco portable), publicamos
// un paquete falso `node_modules/vscode` dentro de la carpeta de extensiones:
// así `require("vscode")` se resuelve naturalmente igual en Node y en Bun.

const commands = new Map();
const warned = new Set();

// Promesas de UI pendientes: id (`uiN`) → { resolve, original? }.
// `original` guarda los items tal como los pasó la extensión (strings u
// objetos) para devolver el item elegido, no su representación plana.
const pendingUi = new Map();
let uiSeq = 0;

function send(msg) {
  try {
    process.stdout.write(JSON.stringify(msg) + "\n");
  } catch {
    /* stdout cerrado */
  }
}
function notify(method, params) {
  send({ method, params });
}
function respond(id, result) {
  send({ id, result });
}
function respondError(id, message) {
  send({ id, error: String(message) });
}

// --- Shim mínimo de la API vscode.* -----------------------------------------
const realApi = {
  version: "1.0.0-obsidium",
  commands: {
    registerCommand(name, cb) {
      commands.set(name, cb);
      return { dispose() { commands.delete(name); } };
    },
    executeCommand(name, ...args) {
      return Promise.resolve(commands.get(name)?.(...args));
    },
    registerTextEditorCommand(name, cb) {
      return realApi.commands.registerCommand(name, (...a) => cb(() => {}, ...a));
    },
  },
  window: {
    // Documento falso del último openText/changeText (null si no hay ninguno).
    // Getter para calcularlo en el momento del acceso.
    get activeTextEditor() {
      if (!lastOpenPath || !textMap.has(lastOpenPath)) return null;
      const doc = makeDocument(lastOpenPath, languageFromPath(lastOpenPath));
      const pos = new realApi.Position(0, 0);
      return {
        document: doc,
        selection: { anchor: pos, active: pos, start: pos, end: pos },
        // edit() es mínima: expone un builder sin efecto real. Las ediciones de
        // verdad llegan al núcleo vía los TextEdits de los proveedores.
        edit: async (cb) => {
          try {
            cb({
              replace: () => {},
              insert: () => {},
              delete: () => {},
              setEndOfLine: () => {},
            });
            return true;
          } catch {
            return false;
          }
        },
      };
    },
    showInformationMessage: (msg, ...rest) => showMessage("info", msg, ...rest),
    showWarningMessage: (msg, ...rest) => showMessage("warning", msg, ...rest),
    showErrorMessage: (msg, ...rest) => showMessage("error", msg, ...rest),
    // UI asíncrona: notificamos con un id y devolvemos una promesa que el
    // frontend resuelve más tarde con resolveQuickPick { id, picked }.
    showQuickPick(items, options) {
      const original = Array.isArray(items) ? [...items] : [];
      const id = `ui${++uiSeq}`;
      return new Promise((resolve) => {
        pendingUi.set(id, { resolve, original });
        notify("window_quickpick", {
          id,
          items: original.map(normalizeQuickItem),
          placeHolder: options?.placeHolder,
          canPickMany: options?.canPickMany ?? false,
          ignoreFocusOut: options?.ignoreFocusOut ?? false,
        });
      });
    },
    // Igual pero con resolveInputBox { id, value } (value omitido/null → undefined).
    showInputBox(options) {
      const id = `ui${++uiSeq}`;
      return new Promise((resolve) => {
        pendingUi.set(id, { resolve });
        notify("window_inputbox", {
          id,
          placeholder: options?.placeHolder,
          value: options?.value,
          prompt: options?.prompt,
          password: options?.password ?? false,
        });
      });
    },
    createOutputChannel: (name) => ({
      name,
      appendLine: (l) => notify("log", `[${name}] ${l}`),
      append: (l) => notify("log", `[${name}] ${l}`),
      show: () => {},
      dispose: () => {},
    }),
  },
  workspace: {
    workspaceFolders: [],
    name: undefined,
    getConfiguration: () => ({ get: () => undefined, has: () => false }),
    onDidSaveTextDocument: () => ({ dispose() {} }),
    // No-op deliberado: el host NO conoce la ruta del vault del usuario (esa
    // ruta vive en el núcleo Rust). Implementarlo con node:fs sobre
    // extensionsDirPath sería el alcance equivocado. Ver EXT-API-NOTES.md.
    findFiles: (include, exclude) => {
      warnNotImplemented(
        "workspace.findFiles",
        "requiere integración con el núcleo Rust (el host no conoce la ruta del vault del usuario); devuelve undefined en lugar de Uri[]"
      );
      return Promise.resolve(undefined);
    },
    openTextDocument: (uriOrPath) => {
      warnNotImplemented(
        "workspace.openTextDocument",
        "requiere integración con el núcleo Rust (el host no conoce la ruta del vault del usuario); devuelve undefined en lugar de TextDocument"
      );
      return Promise.resolve(undefined);
    },
    onDidChangeTextDocument: () => ({ dispose() {} }),
    onDidOpenTextDocument: () => ({ dispose() {} }),
    onWillSaveTextDocument: () => ({ dispose() {} }),
    applyEdit: () => {
      warnNotImplemented(
        "workspace.applyEdit",
        "requiere integración con el núcleo Rust para aplicar WorkspaceEdit a la UI; devuelve false"
      );
      return Promise.resolve(false);
    },
  },
  languages: {
    registerCompletionItemProvider(selector, provider, ...triggerCharacters) {
      const id = `p${++providerSeq}`;
      const langs = normalizeSelector(selector);
      providers.set(id, { langs, triggerCharacters, provider });
      notify("provider_registered", { id, languages: langs, triggerCharacters });
      return { dispose() { providers.delete(id); } };
    },
    // Formateo de documento completo: provider.provideDocumentFormattingEdits(
    // document, options, token) → TextEdit[].
    registerDocumentFormattingEditProvider(selector, provider) {
      const id = `f${++formatterSeq}`;
      formatters.set(id, { langs: normalizeSelector(selector), provider, range: false });
      return { dispose() { formatters.delete(id); } };
    },
    // Formateo de un rango: provider.provideDocumentRangeFormattingEdits(
    // document, range, options, token) → TextEdit[].
    registerDocumentRangeFormattingEditProvider(selector, provider) {
      const id = `f${++formatterSeq}`;
      formatters.set(id, { langs: normalizeSelector(selector), provider, range: true });
      return { dispose() { formatters.delete(id); } };
    },
    registerHoverProvider: () => ({ dispose() {} }),
    createDiagnosticCollection: (name) => ({
      name,
      set(uri, diagnostics) {
        notify("diagnostics", {
          owner: name,
          uri: typeof uri === "string" ? uri : uri?.toString?.() ?? String(uri),
          diagnostics: diagnostics ?? [],
        });
      },
      delete() {},
      clear() {},
      dispose() {},
    }),
  },
  Uri: {
    file: (p) => ({
      fsPath: p,
      scheme: "file",
      path: p.replace(/\\/g, "/"),
      toString: () => "file:///" + p.replace(/\\/g, "/"),
      with: () => realApi.Uri.file(p),
    }),
  },
  Diagnostic: class {
    constructor(range, message, severity) {
      this.range = range;
      this.message = message;
      this.severity = severity ?? 0;
      this.source = "";
    }
  },
  DiagnosticSeverity: { Error: 0, Warning: 1, Information: 2, Hint: 3 },
  Range: class {
    constructor(sl, sc, el, ec) {
      this.start = { line: sl, character: sc };
      this.end = { line: el ?? sl, character: ec ?? sc };
    }
  },
  // TextEdit: { range, newText }. Necesario para los proveedores de formateo
  // (antes `new vscode.TextEdit(...)` caía en el Proxy y devolvía undefined).
  TextEdit: class TextEdit {
    constructor(range, newText) {
      this.range = range;
      this.newText = newText;
    }
    static replace(range, newText) {
      return new TextEdit(range, newText);
    }
    static insert(position, newText) {
      return new TextEdit(
        new realApi.Range(position.line, position.character, position.line, position.character),
        newText
      );
    }
    static delete(range) {
      return new TextEdit(range, "");
    }
  },
  Position: class {
    constructor(line, character) {
      this.line = line;
      this.character = character;
    }
  },
  // EventEmitter real (mínimo): los proveedores de vistas lo usan para
  // onDidChangeTreeData / onDidReceiveMessage. `.event` es un Event (función
  // que suscribe y devuelve un Disposable), como en la API real.
  EventEmitter: class {
    constructor() {
      this._listeners = [];
    }
    get event() {
      return (cb) => {
        this._listeners.push(cb);
        return {
          dispose: () => {
            const i = this._listeners.indexOf(cb);
            if (i >= 0) this._listeners.splice(i, 1);
          },
        };
      };
    }
    on(cb) {
      return this.event(cb);
    }
    fire(payload) {
      for (const listener of [...this._listeners]) {
        try {
          listener(payload);
        } catch (e) {
          notify("log", `error en listener de EventEmitter: ${e?.message ?? e}`);
        }
      }
    }
    dispose() {
      this._listeners = [];
    }
  },
  Disposable: class {
    constructor(fn) {
      this._fn = fn;
    }
    dispose() {
      this._fn?.();
    }
  },
  ThemeIcon: class {},
  MarkdownString: class {
    constructor(value) {
      this.value = String(value ?? "");
    }
  },
};

// --- Statics/enums del scan Open VSX (dic 2026) ------------------------------
// Añadidos POST-definición para no pisar las implementaciones de arriba.

realApi.ViewColumn = { Active: -1, Beside: -2, One: 1, Two: 2, Three: 3, Four: 4, Five: 5, Six: 6, Seven: 7, Eight: 8, Nine: 9 };
realApi.ConfigurationTarget = { Global: 1, Workspace: 2, WorkspaceFolder: 3 };
realApi.ProgressLocation = { SourceControl: 1, Window: 10, Notification: 15 };
realApi.FileType = { Unknown: 0, File: 1, Directory: 2, SymbolicLink: 64 };
realApi.l10n = {
  t: (message, ...args) => {
    if (typeof message === "object" && message !== null) message = message.message ?? String(message);
    return String(message).replace(/\{(\d+)\}/g, (_, i) => String(args[Number(i)] ?? `{${i}}`));
  },
};

// --- Vistas (views / viewsContainers) ----------------------------------------
// vscode.window.createTreeView(id, { treeDataProvider }) y
// vscode.window.registerWebviewViewProvider(viewId, provider). El frontend
// pinta el sidebar y pide los datos con provideTree / provideWebview; el host
// solo guarda proveedores y serializa a JSON plano (los elementos se pasan
// como JSON entre peticiones, así que getChildren(element) recibe la versión
// serializada del TreeItem, no la instancia original).

realApi.TreeItemCollapsibleState = { None: 0, Collapsed: 1, Expanded: 2 };

realApi.TreeItem = class TreeItem {
  constructor(labelOrItem, collapsibleState) {
    if (labelOrItem && typeof labelOrItem === "object") {
      this.label = labelOrItem.label ?? "";
      this.id = labelOrItem.id;
    } else {
      this.label = String(labelOrItem ?? "");
    }
    this.collapsibleState = collapsibleState ?? realApi.TreeItemCollapsibleState.None;
    this.description = undefined;
    this.tooltip = undefined;
    this.command = undefined;
    this.contextValue = undefined;
  }
};

// Estado de las vistas registradas por las extensiones activas.
const treeViews = new Map(); // viewId → { provider, name }
const webviewViews = new Map(); // viewId → provider (registerWebviewViewProvider)
const webviewShims = new Map(); // viewId → shim webviewView ya resuelto
const webviewHtml = new Map(); // viewId → último html puesto por la extensión
const webviewMsgListeners = new Map(); // viewId → callbacks onDidReceiveMessage

// Nombre de una vista según el manifiesto (contributes.views), o el propio id.
function viewNameFromManifest(viewId) {
  const groups = manifest?.contributes?.views ?? {};
  for (const defs of Object.values(groups)) {
    for (const d of Array.isArray(defs) ? defs : []) {
      if (d?.id === viewId) return d.name ?? d.id;
    }
  }
  return viewId;
}

// onDidChangeTreeData puede ser un Event (función) o el propio EventEmitter
// (con .event). El .fire() del proveedor notifica tree_changed al frontend.
function subscribeTreeChanges(viewId, provider) {
  const ev = provider.onDidChangeTreeData;
  const listener = () => notify("tree_changed", { viewId });
  try {
    if (typeof ev === "function") ev(listener);
    else if (typeof ev?.event === "function") ev.event(listener);
  } catch (e) {
    notify("log", `no se pudo suscribir onDidChangeTreeData (${viewId}): ${e?.message ?? e}`);
  }
}

// Al terminar de activar una extensión: notifica los viewsContainers y views
// declarados en el manifiesto (acepta tanto la forma de arrays de VSCode
// { activitybar: [ { id, title, icon } ] } como la forma de mapa
// { id: { title, icon } }).
function notifyManifestViews() {
  const contribs = manifest?.contributes ?? {};
  const containers = [];
  for (const [location, defs] of Object.entries(contribs.viewsContainers ?? {})) {
    const list = Array.isArray(defs)
      ? defs
      : Object.entries(defs ?? {}).map(([id, d]) => ({ id, ...d }));
    for (const d of list) {
      if (d?.id) {
        containers.push({
          id: d.id,
          title: d.title ?? d.name ?? d.id,
          icon: d.icon ?? null,
          location,
        });
      }
    }
  }
  const views = [];
  for (const [containerId, defs] of Object.entries(contribs.views ?? {})) {
    for (const d of Array.isArray(defs) ? defs : []) {
      if (!d?.id) continue;
      views.push({
        id: d.id,
        name: d.name ?? d.id,
        container: containerId,
        kind: d.type === "webview" || webviewViews.has(d.id) ? "webview" : "tree",
      });
    }
  }
  if (containers.length || views.length) {
    notify("views_registered", { containers, views });
    notify(
      "log",
      `vistas declaradas: ${views.map((v) => `${v.id} (${v.kind})`).join(", ") || "ninguna"}`
    );
  }
}

// Shim de webviewView: el html/postMessage/onDidReceiveMessage del webview.
function makeWebviewViewShim(viewId) {
  let shim = webviewShims.get(viewId);
  if (shim) return shim;
  if (!webviewMsgListeners.has(viewId)) webviewMsgListeners.set(viewId, []);
  shim = {
    webview: {
      get html() {
        return webviewHtml.get(viewId) ?? "";
      },
      set html(value) {
        webviewHtml.set(viewId, String(value ?? ""));
        notify("webview_html", { viewId, html: String(value ?? "") });
      },
      postMessage: (msg) => {
        notify("webview_message", { viewId, msg });
        return Promise.resolve(true);
      },
      onDidReceiveMessage: (cb) => {
        const list = webviewMsgListeners.get(viewId) ?? [];
        list.push(cb);
        return {
          dispose() {
            const i = list.indexOf(cb);
            if (i >= 0) list.splice(i, 1);
          },
        };
      },
      asWebviewUri: (uri) => uri,
      cspSource: "https://*.vscode-cdn.net",
    },
    visible: true,
    title: undefined,
    show() {
      this.visible = true;
    },
    onDidDispose: () => ({ dispose() {} }),
    onDidChangeVisibility: () => ({ dispose() {} }),
  };
  webviewShims.set(viewId, shim);
  return shim;
}

Object.assign(realApi.window, {
  createTreeView(viewId, options) {
    const provider = options?.treeDataProvider;
    if (!provider || typeof provider.getChildren !== "function") {
      warnNotImplemented(
        "window.createTreeView",
        "options.treeDataProvider sin getChildren; se ignora"
      );
      return { dispose() {} };
    }
    const name = viewNameFromManifest(viewId);
    treeViews.set(viewId, { provider, name });
    subscribeTreeChanges(viewId, provider);
    notify("view_registered", { viewId, name });
    return { dispose() { treeViews.delete(viewId); } };
  },
  registerWebviewViewProvider(viewId, provider, _options) {
    if (!provider || typeof provider.resolveWebviewView !== "function") {
      warnNotImplemented(
        "window.registerWebviewViewProvider",
        "provider sin resolveWebviewView; se ignora"
      );
      return { dispose() {} };
    }
    webviewViews.set(viewId, provider);
    return { dispose() { webviewViews.delete(viewId); } };
  },
});

Object.assign(realApi.Position, {
  create: (line, character) => new realApi.Position(line, character ?? 0),
  is: (obj) => obj instanceof realApi.Position || (typeof obj === "object" && obj !== null && typeof obj.line === "number" && typeof obj.character === "number"),
});
Object.assign(realApi.Range, {
  is: (obj) => obj instanceof realApi.Range || (typeof obj === "object" && obj !== null && "start" in obj && "end" in obj),
});
Object.assign(realApi.TextEdit, {
  replace: (range, newText) => new realApi.TextEdit(range, newText),
  insert: (position, newText) => new realApi.TextEdit({ start: position, end: position }, newText),
  delete: (range) => new realApi.TextEdit(range, ""),
  is: (obj) => obj instanceof realApi.TextEdit || (typeof obj === "object" && obj !== null && "range" in obj && "newText" in obj),
});

Object.assign(realApi.Uri, {
  from: (obj) => realApi.Uri.file(obj?.fsPath ?? obj?.path ?? String(obj)),
  joinPath: (base, ...segments) => realApi.Uri.file(path.join(base?.fsPath ?? String(base), ...segments)),
});

realApi.WorkspaceEdit = class WorkspaceEdit {
  constructor() {
    this._edits = [];
  }
  replace(uri, range, newText) {
    this._edits.push({ path: uri?.fsPath ?? String(uri), range, newText });
  }
  insert(uri, position, newText) {
    this._edits.push({ path: uri?.fsPath ?? String(uri), range: { start: position, end: position }, newText });
  }
  delete(uri, range) {
    this._edits.push({ path: uri?.fsPath ?? String(uri), range, newText: "" });
  }
  get size() {
    return this._edits.length;
  }
  entries() {
    return this._edits.map((e) => [realApi.Uri.file(e.path), [e]]);
  }
};

// TextDocument con statics create/update (29 extensiones lo usan): registra
// el texto y notifica al núcleo para abrir el documento en el editor.
realApi.TextDocument = class TextDocument {
  constructor(uri, languageId, version = 1, content = "") {
    this.uri = typeof uri === "string" ? realApi.Uri.file(uri) : uri;
    this.languageId = languageId ?? "";
    this.version = version;
    this._text = content;
  }
  getText() {
    return this._text;
  }
  static create(uriArg, languageId, version = 1, content = "") {
    const p = uriArg?.fsPath ?? String(uriArg);
    textMap.set(p, content);
    notify("open_document", { path: p, text: content });
    return makeDocument(p, languageId ?? inferLanguage(p));
  }
  static update(doc, changes, _version) {
    const p = doc?.uri?.fsPath;
    if (!p) return doc;
    let text = textMap.get(p) ?? "";
    for (const c of changes ?? []) {
      if (c.range === undefined) text = c.text ?? "";
      else {
        const d = makeDocument(p, doc.languageId);
        const s = d.offsetAt(c.range.start);
        const e = d.offsetAt(c.range.end);
        text = text.slice(0, s) + (c.text ?? "") + text.slice(e);
      }
    }
    textMap.set(p, text);
    notify("open_document", { path: p, text });
    return doc;
  }
};

Object.assign(realApi.window, {
  showTextDocument: async (doc) => {
    const p = doc?.uri?.fsPath ?? String(doc?.uri ?? doc ?? "");
    notify("open_document", { path: p });
    return { document: doc, editable: true };
  },
  withProgress: async (_options, task) => {
    // MVP: ejecuta la tarea directamente (el progreso es cosmético).
    const token = {
      isCancellationRequested: false,
      onCancellationRequested: () => ({ dispose() {} }),
    };
    return await task({ report() {} }, token);
  },
});

// workspace.fs real: opera sobre el vault (la ruta llega vía setCwd/ping).
function vaultPath(uri) {
  const raw = typeof uri === "string" ? uri : uri?.fsPath ?? uri?.path ?? String(uri);
  return path.isAbsolute(raw) ? raw : path.join(vaultDir ?? process.cwd(), raw);
}

function inferLanguage(p) {
  const ext = path.extname(p).toLowerCase();
  return (
    {
      ".rs": "rust", ".md": "markdown", ".markdown": "markdown", ".py": "python",
      ".ts": "typescript", ".tsx": "typescript", ".js": "javascript", ".jsx": "javascript",
      ".mjs": "javascript", ".cjs": "javascript", ".json": "json", ".css": "css",
      ".html": "html", ".toml": "toml", ".yaml": "yaml", ".yml": "yaml",
    }[ext] ?? "plaintext"
  );
}

Object.assign(realApi.workspace, {
  fs: {
    readFile: async (uri) => fs.readFile(vaultPath(uri)),
    readDirectory: async (uri) =>
      fs
        .readdirSync(vaultPath(uri), { withFileTypes: true })
        .map((d) => [d.name, d.isDirectory() ? realApi.FileType.Directory : realApi.FileType.File]),
    writeFile: async (uri, content) => {
      const p = vaultPath(uri);
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(p, content);
    },
    delete: async (uri, opts) => fs.rmSync(vaultPath(uri), { recursive: !!opts?.recursive, force: true }),
    rename: async (src, dst) => fs.renameSync(vaultPath(src), vaultPath(dst)),
    createDirectory: async (uri) => fs.mkdirSync(vaultPath(uri), { recursive: true }),
    stat: async (uri) => {
      const st = fs.statSync(vaultPath(uri));
      return {
        size: st.size,
        mtime: st.mtimeMs,
        ctime: st.ctimeMs,
        type: st.isDirectory() ? realApi.FileType.Directory : realApi.FileType.File,
      };
    },
  },
  applyEdit: async (edit) => {
    const edits = edit?._edits ?? [];
    notify("workspace_edit", {
      edits: edits.map((e) => ({ path: e.path, range: e.range, newText: e.newText })),
    });
    return true;
  },
  openTextDocument: async (arg) => {
    const p = typeof arg === "string" ? arg : arg?.fsPath ?? String(arg);
    const abs = path.isAbsolute(p) ? p : path.join(vaultDir ?? ".", p);
    const text = fs.readFileSync(abs, "utf8");
    textMap.set(abs, text);
    return makeDocument(abs, inferLanguage(abs));
  },
  textDocuments: [],
});

// Proxy: cualquier parte de la API que no implementemos responde con un
// no-op en lugar de reventar la activación de la extensión.
const vscode = new Proxy(realApi, {
  get(target, prop) {
    if (prop in target) return target[prop];
    const key = String(prop);
    if (!warned.has(key)) {
      warned.add(key);
      notify("log", `vscode.${key} no está implementado en Obsidium (se ignora)`);
    }
    return function () {
      return undefined;
    };
  },
});

// Publicamos el shim como paquete `vscode` resolvible por las extensiones:
// extensionsDir/node_modules/vscode → así `require("vscode")` funciona
// idéntico en Node y en Bun, sin parchear módulos internos.
globalThis.__obsidiumVscodeApi = vscode;

function ensureVscodeShim(extensionsDir) {
  const dir = path.join(extensionsDir, "node_modules", "vscode");
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(
    path.join(dir, "package.json"),
    JSON.stringify({ name: "vscode", version: "1.0.0", main: "index.js" }, null, 2)
  );
  fs.writeFileSync(
    path.join(dir, "index.js"),
    "// Shim de la API vscode.* de Obsidium (runtime-agnostic: Node o Bun)\nmodule.exports = globalThis.__obsidiumVscodeApi;\n"
  );
}

// --- Activación de extensiones ----------------------------------------------
let extPath = null;
let manifest = null;
let extensionsDirPath = null;
let vaultDir = null;

// Proveedores registrados por la extensión (puenteados a Monaco desde Rust).
const providers = new Map();
let providerSeq = 0;
// Proveedores de formateo (los atiende el propio host vía "provideFormatting").
const formatters = new Map(); // id → { langs, provider, range }
let formatterSeq = 0;
// Texto de los documentos abiertos (lo envía el núcleo Rust).
const textMap = new Map();
// Último documento abierto (para window.activeTextEditor).
let lastOpenPath = null;

// Idioma aproximado a partir de la extensión del archivo (para el documento
// falso de activeTextEditor; el núcleo no nos envía el language id).
function languageFromPath(p) {
  const ext = path.extname(p).slice(1).toLowerCase();
  const map = {
    js: "javascript", mjs: "javascript", cjs: "javascript", jsx: "javascript",
    ts: "typescript", tsx: "typescript",
    json: "json", md: "markdown", css: "css", scss: "scss", html: "html",
    py: "python", rs: "rust", go: "go", toml: "toml", yaml: "yaml", yml: "yaml",
    xml: "xml", sql: "sql", sh: "shellscript",
  };
  return map[ext] ?? "plaintext";
}

// Warning único para APIs no-op deliberadas (documentadas en EXT-API-NOTES.md).
function warnNotImplemented(api, detail) {
  const key = `noop:${api}`;
  if (warned.has(key)) return;
  warned.add(key);
  notify("log", `vscode.${api} no está implementado en Obsidium: ${detail}`);
}

// Items de quickpick/mensajes → representación plana para el frontend.
function normalizeQuickItem(item) {
  if (typeof item === "string") return { label: item };
  return {
    label: item?.label ?? "",
    description: item?.description,
    detail: item?.detail,
  };
}
function normalizeMessageItem(item) {
  if (typeof item === "string") return { title: item };
  return { title: item?.title ?? "", isCloseAffordance: !!item?.isCloseAffordance };
}

// Mensajes de window.*: si hay items (strings, MessageItem, o un array de
// ellos en el segundo parámetro) la promesa queda pendiente hasta que el
// frontend responda con resolveMessage { id, picked }. Sin items, resuelve
// undefined inmediatamente (igual que antes).
function showMessage(kind, message, ...rest) {
  const original = [];
  for (const r of rest) {
    if (Array.isArray(r)) original.push(...r);
    else if (typeof r === "string") original.push(r);
    else if (r && typeof r === "object" && "title" in r) original.push(r);
    // Los objetos tipo MessageOptions ({ modal: true }) se ignoran.
  }
  if (!original.length) {
    notify("window_message", { kind, message: String(message), items: [] });
    return Promise.resolve(undefined);
  }
  const id = `ui${++uiSeq}`;
  return new Promise((resolve) => {
    pendingUi.set(id, { resolve, original });
    notify("window_message", { id, kind, message: String(message), items: original.map(normalizeMessageItem) });
  });
}

// Resuelve una promesa de UI pendiente. `picked` acepta:
//   - número → índice en los items originales (recomendado para el frontend)
//   - string → primer item cuyo label/title coincida
//   - null/undefined/otro → undefined (cancelado/despedido)
// Devuelve true si había una promesa pendiente con ese id.
function resolvePending(id, picked) {
  const entry = pendingUi.get(id);
  if (!entry) return false;
  pendingUi.delete(id);
  let value;
  if (typeof picked === "number" && entry.original) {
    value = entry.original[picked];
  } else if (typeof picked === "string" && entry.original) {
    value = entry.original.find((it) => {
      const label = typeof it === "string" ? it : (it?.label ?? it?.title);
      return label === picked;
    });
  }
  entry.resolve(value);
  return true;
}

function normalizeSelector(selector) {
  const langs = [];
  for (const item of Array.isArray(selector) ? selector : [selector]) {
    if (typeof item === "string") langs.push(item);
    else if (item?.language) langs.push(item.language);
  }
  return langs;
}

function makeDocument(p, language) {
  const text = textMap.get(p) ?? "";
  const uri = realApi.Uri.file(p);
  const lines = text.split("\n");
  return {
    uri,
    languageId: language,
    lineCount: lines.length,
    getText: (range) => {
      if (!range) return text;
      const startLine = range.start.line, startChar = range.start.character;
      const endLine = range.end.line, endChar = range.end.character;
      let out = "";
      for (let i = startLine; i <= endLine && i < lines.length; i++) {
        const lineText = lines[i];
        const from = i === startLine ? startChar : 0;
        const to = i === endLine ? endChar : lineText.length;
        out += lineText.slice(from, to);
        if (i < endLine) out += "\n";
      }
      return out;
    },
    lineAt: (n) => ({ lineNumber: n, text: lines[n] ?? "", range: new realApi.Range(n, 0, n, (lines[n] ?? "").length) }),
    getWordUntilPosition: (pos) => {
      const lineText = lines[pos.line] ?? "";
      let start = pos.character, end = pos.character;
      const isWord = (c) => /[\w$.]/.test(c);
      while (start > 0 && isWord(lineText[start - 1])) start--;
      while (end < lineText.length && isWord(lineText[end])) end++;
      return { word: lineText.slice(start, end), startColumn: start + 1, endColumn: end + 1 };
    },
    positionAt: (offset) => {
      let acc = 0;
      for (let i = 0; i < lines.length; i++) {
        const len = lines[i].length + 1;
        if (acc + len > offset) return new realApi.Position(i, offset - acc);
        acc += len;
      }
      return new realApi.Position(lines.length - 1, 0);
    },
    offsetAt: (pos) => {
      let acc = 0;
      for (let i = 0; i < pos.line && i < lines.length; i++) acc += lines[i].length + 1;
      return acc + pos.character;
    },
  };
}

// Reporte honesto de compatibilidad según lo que la extensión declara.
const SUPPORTED_CONTRIBS = new Set([
  "commands", "languages", "keybindings", "configuration", "snippets", "themes",
  "views", "viewsContainers", "grammars",
]);
function compatibilityReport(m) {
  const supported = [];
  const unsupported = [];
  const contribs = m.contributes ?? {};
  for (const key of Object.keys(contribs)) {
    (SUPPORTED_CONTRIBS.has(key) ? supported : unsupported).push(key);
  }
  if (m.activationEvents?.length) supported.push("activationEvents");
  return { supported, unsupported };
}

async function loadExtension(p) {
  extPath = p;
  ensureVscodeShim(extensionsDirPath ?? path.dirname(p));
  manifest = JSON.parse(fs.readFileSync(path.join(p, "package.json"), "utf8"));
  const entry = manifest.main ?? "extension.js";
  const entryAbs = path.resolve(p, entry);
  if (!fs.existsSync(entryAbs)) {
    throw new Error(`entrypoint no encontrado: ${entry}`);
  }
  const mod = require(entryAbs);
  const context = {
    subscriptions: [],
    extensionPath: p,
    extensionUri: realApi.Uri.file(p),
    globalState: { get: () => undefined, update: async () => {} },
    workspaceState: { get: () => undefined, update: async () => {} },
    asAbsolutePath: (rel) => path.join(p, rel),
    extensionMode: 1,
  };
  if (typeof mod?.activate === "function") {
    await mod.activate(context);
  } else if (typeof mod === "function") {
    await mod(context);
  }
  // Si la extensión declara contribuciones de tema, notificamos sus colores.
  loadThemes(p);
  // Idiomas y gramáticas TextMate declarados (contributes.languages /
  // contributes.grammars): se notifican al frontend para conectarlos con
  // Monaco vía el puente de src/grammars.ts.
  loadGrammars(p);
  // Vistas declaradas en el manifiesto (views / viewsContainers): el frontend
  // crea las secciones del sidebar. Los proveedores ya están registrados si
  // activate() llamó a createTreeView/registerWebviewViewProvider.
  notifyManifestViews();
  return {
    name: manifest.displayName ?? manifest.name,
    id: manifest.publisher ? `${manifest.publisher}.${manifest.name}` : manifest.name,
    version: manifest.version,
    activated: true,
    commands: [...commands.keys()],
    compatibility: compatibilityReport(manifest),
  };
}

async function provideCompletions({ path, language, line, character }) {
  const doc = makeDocument(path, language);
  const pos = new realApi.Position(line, character);
  const items = [];
  for (const [, p] of providers) {
    if (p.langs.length && !p.langs.includes(language)) continue;
    try {
      const result = await p.provider.provideCompletionItems(doc, pos, {
        isCancelled: false,
      });
      if (Array.isArray(result)) items.push(...result);
      else if (result && Array.isArray(result.items)) items.push(...result.items);
    } catch (e) {
      notify("log", `error en proveedor de completado: ${e?.message ?? e}`);
    }
  }
  return items.map((item) => ({
    label: typeof item.label === "string" ? item.label : item.label?.label ?? "",
    insertText: item.insertText ?? (typeof item.label === "string" ? item.label : item.label?.label ?? ""),
    detail: item.detail,
    documentation:
      typeof item.documentation === "string" || item.documentation == null
        ? item.documentation
        : item.documentation.value,
    kind: item.kind,
    sortText: item.sortText,
    filterText: item.filterText,
  }));
}

// Serializa posiciones/rangos/TextEdits a JSON plano (los proveedores pueden
// devolver instancias de vscode.Range / vscode.TextEdit o objetos planos).
function serializePosition(p) {
  return { line: p?.line ?? 0, character: p?.character ?? 0 };
}
function serializeRange(r) {
  if (r && r.start && r.end) {
    return { start: serializePosition(r.start), end: serializePosition(r.end) };
  }
  return { start: serializePosition(undefined), end: serializePosition(undefined) };
}
function serializeTextEdit(e) {
  if (e == null) return null;
  if (typeof e === "string") {
    return { range: { start: { line: 0, character: 0 }, end: { line: 0, character: 0 } }, newText: e };
  }
  return { range: serializeRange(e.range), newText: String(e.newText ?? "") };
}

// Itera los proveedores de formateo registrados que acepten `language` y
// devuelve los TextEdits serializados [{ range: {start,end}, newText }].
async function provideFormatting({ path: docPath, language, options, range }) {
  const doc = makeDocument(docPath, language);
  const fmtOptions = options ?? { tabSize: 4, insertSpaces: true };
  const token = { isCancelled: false };
  const edits = [];
  for (const [, f] of formatters) {
    if (f.langs.length && !f.langs.includes(language)) continue;
    try {
      let result;
      if (f.range) {
        // Rango pedido por el frontend, o el documento completo por defecto.
        const r = range
          ? new realApi.Range(range.start.line, range.start.character, range.end.line, range.end.character)
          : new realApi.Range(
              0, 0,
              doc.lineCount - 1,
              doc.lineAt(doc.lineCount - 1).text.length
            );
        result = await f.provider.provideDocumentRangeFormattingEdits(doc, r, fmtOptions, token);
      } else {
        result = await f.provider.provideDocumentFormattingEdits(doc, fmtOptions, token);
      }
      if (Array.isArray(result)) edits.push(...result);
    } catch (e) {
      notify("log", `error en proveedor de formateo: ${e?.message ?? e}`);
    }
  }
  return edits.map(serializeTextEdit).filter(Boolean);
}

// Vista de árbol: getChildren(element?) → getTreeItem(item) → JSON plano.
// `element` es null (raíz) o el TreeItem serializado que devolvimos antes.
async function provideTree({ viewId, element }) {
  const entry = treeViews.get(viewId);
  if (!entry) throw new Error(`tree view no registrado: ${viewId}`);
  const provider = entry.provider;
  let children;
  try {
    children = await provider.getChildren(element ?? undefined);
  } catch (e) {
    notify("log", `error en getChildren (${viewId}): ${e?.message ?? e}`);
    children = [];
  }
  const list = Array.isArray(children) ? children : [];
  return list.map((item, i) => {
    let ti = item;
    if (typeof provider.getTreeItem === "function") {
      try {
        const mapped = provider.getTreeItem(item);
        if (mapped) ti = mapped;
      } catch (e) {
        notify("log", `error en getTreeItem (${viewId}): ${e?.message ?? e}`);
      }
    }
    const rawLabel = typeof ti?.label === "string" ? ti.label : ti?.label?.label;
    const label = rawLabel ?? String(item?.label ?? item ?? `item ${i}`);
    const tooltip =
      ti?.tooltip == null ? null : typeof ti.tooltip === "string" ? ti.tooltip : ti.tooltip?.value ?? null;
    return {
      id: ti?.id ?? null,
      label,
      description: ti?.description ?? null,
      tooltip,
      collapsibleState: typeof ti?.collapsibleState === "number" ? ti.collapsibleState : 0,
      // El comando del TreeItem se expone tal cual: el frontend lo ejecuta con
      // ext_command → runCommand.
      command: ti?.command?.command ?? null,
      contextValue: ti?.contextValue ?? null,
    };
  });
}

// Vista webview: resuelve el provider una vez por viewId con el shim y
// devuelve el html actual (si la extensión ya lo puso).
async function provideWebview({ viewId }) {
  const provider = webviewViews.get(viewId);
  if (!provider) throw new Error(`webview view no registrado: ${viewId}`);
  if (!webviewShims.has(viewId)) {
    const view = makeWebviewViewShim(viewId);
    try {
      await provider.resolveWebviewView(view, { hidden: false }, { isCancellationRequested: false });
    } catch (e) {
      notify("log", `error en resolveWebviewView (${viewId}): ${e?.message ?? e}`);
    }
  }
  return { viewId, html: webviewHtml.get(viewId) ?? null };
}

// Mensaje del frontend (el iframe mandó { __obsidiumExt, viewId, msg }) →
// callbacks onDidReceiveMessage registrados por la extensión.
function webviewPostMessageToExt({ viewId, msg }) {
  const list = webviewMsgListeners.get(viewId) ?? [];
  for (const cb of [...list]) {
    try {
      cb(msg);
    } catch (e) {
      notify("log", `error en onDidReceiveMessage (${viewId}): ${e?.message ?? e}`);
    }
  }
  return list.length;
}

// Temas declarados en contributes.themes: leemos el primer JSON de tema
// (formato VSCode) y notificamos `theme` { name, colors } con los workbench
// colors (editor.background, sideBar.background, statusBar.background, ...).
// Nota: se notifica el primer tema declarado; la selección activa la haría el
// núcleo/frontend (aquí no conocemos cuál está aplicado).
function loadThemes(p) {
  const themes = manifest?.contributes?.themes;
  if (!Array.isArray(themes) || !themes.length) return;
  const first = themes[0];
  if (!first?.path) return;
  const themePath = path.resolve(p, first.path);
  if (!fs.existsSync(themePath)) {
    notify("log", `tema declarado no encontrado: ${first.path}`);
    return;
  }
  try {
    const data = JSON.parse(fs.readFileSync(themePath, "utf8"));
    const colors = data.colors ?? {};
    // tokenColors: reglas de color por scope TextMate (si el tema las trae).
    // El frontend las usa como tema del Registry de monaco-textmate para que
    // los resaltados de las gramáticas de extensiones salgan coloreados.
    const tokenColors = Array.isArray(data.tokenColors) ? data.tokenColors : undefined;
    notify("theme", { name: first.label ?? data.name ?? manifest.name, colors, tokenColors });
    notify("log", `tema cargado: ${first.label ?? data.name ?? manifest.name} (${Object.keys(colors).length} colores)`);
  } catch (e) {
    notify("log", `error leyendo el tema: ${e?.message ?? e}`);
  }
}

// Gramáticas TextMate declaradas en contributes.grammars:
//   [{ language, scopeName, path }]
// Leemos cada archivo (JSON, posiblemente con comentarios // o /* */ y comas
// finales) y notificamos `ext-grammar` { language, scopeName, content } con el
// JSON como string (puede ser grande; se envía igual). Los archivos .tmLanguage
// (XML plist) se ignoran con un aviso: sin parser plist en el host no hay
// forma de convertirlos. El frontend (src/grammars.ts) los conecta con Monaco.
//
// También notificamos contributes.languages (alias de idioma) como
// `ext-grammar-language` { id, aliases?, extensions? } ANTES que las
// gramáticas, para que el frontend conozca los alias al registrar el idioma.
function loadGrammars(p) {
  const contribs = manifest?.contributes ?? {};
  const languages = contribs.languages;
  if (Array.isArray(languages)) {
    for (const l of languages) {
      if (!l?.id) continue;
      notify("ext-grammar-language", {
        id: String(l.id),
        aliases: Array.isArray(l.aliases) ? l.aliases : undefined,
        extensions: Array.isArray(l.extensions) ? l.extensions : undefined,
      });
    }
  }
  const grammars = contribs.grammars;
  if (!Array.isArray(grammars)) return;
  for (const g of grammars) {
    if (!g?.scopeName || !g?.path) continue;
    try {
      const file = path.resolve(p, g.path);
      if (!fs.existsSync(file)) {
        notify("log", `gramática declarada no encontrada: ${g.path}`);
        continue;
      }
      if (/\.plist$|\.tmLanguage$/i.test(g.path)) {
        notify("log", `gramática ignorada (plist XML, se requiere JSON): ${g.path}`);
        continue;
      }
      const raw = fs.readFileSync(file, "utf8");
      const content = parseGrammarJson(raw, g.path);
      if (content == null) {
        notify("log", `gramática ignorada (JSON inválido tras limpiar comentarios): ${g.path}`);
        continue;
      }
      notify("ext-grammar", {
        language: typeof g.language === "string" ? g.language : null,
        scopeName: g.scopeName,
        content,
      });
      notify("log", `gramática cargada: ${g.scopeName} (${content.length} bytes)`);
    } catch (e) {
      notify("log", `error leyendo la gramática ${g.path ?? "(sin ruta)"}: ${e?.message ?? e}`);
    }
  }
}

// JSON.parse de una gramática con tolerancia a JSONC (comentarios // y /* */,
// comas finales antes de } o ]). Primero intenta parsear tal cual; si falla
// limpia los comentarios/comas con un escáner conservador que respeta strings
// (un regex simple corrompería patrones como /\/\/.*/ dentro del JSON) y
// reintenta. Devuelve el JSON limpio como string, o null si no se pudo.
function parseGrammarJson(raw, relPath) {
  let text = raw.replace(/^\uFEFF/, "");
  try {
    const data = JSON.parse(text);
    return normalizeGrammar(data);
  } catch {
    /* JSONC: seguimos */
  }
  text = stripJsonComments(text);
  try {
    const data = JSON.parse(text);
    return normalizeGrammar(data);
  } catch (e) {
    notify("log", `JSON inválido en ${relPath}: ${e?.message ?? e}`);
    return null;
  }
}

function normalizeGrammar(data) {
  if (data == null || typeof data !== "object" || Array.isArray(data)) return null;
  const content = JSON.stringify(data);
  return content.length > 0 ? content : null;
}

// Escáner de comentarios JSONC: recorre el texto respetando strings (con
// escapes), elimina // hasta fin de línea y /* */ multilínea (conservando los
// saltos de línea para que los errores apunten a la misma zona) y elimina
// comas colgantes (,} o ,] fuera de strings).
function stripJsonComments(text) {
  let out = "";
  let i = 0;
  let inString = false;
  while (i < text.length) {
    const c = text[i];
    if (inString) {
      out += c;
      if (c === "\\" && i + 1 < text.length) {
        out += text[i + 1];
        i += 2;
        continue;
      }
      if (c === '"') inString = false;
      i++;
      continue;
    }
    if (c === '"') {
      inString = true;
      out += c;
      i++;
      continue;
    }
    if (c === "/" && text[i + 1] === "/") {
      while (i < text.length && text[i] !== "\n") i++;
      continue;
    }
    if (c === "/" && text[i + 1] === "*") {
      i += 2;
      while (i < text.length && !(text[i] === "*" && text[i + 1] === "/")) {
        if (text[i] === "\n") out += "\n";
        i++;
      }
      i += 2;
      continue;
    }
    if (c === ",") {
      // Coma colgante: si tras espacios salto de línea viene } o ], la omitimos.
      let j = i + 1;
      while (j < text.length && /\s/.test(text[j])) j++;
      if (text[j] === "}" || text[j] === "]") {
        i++;
        continue;
      }
    }
    out += c;
    i++;
  }
  return out;
}

async function runCommand(name, args) {
  const fn = commands.get(name);
  if (!fn) throw new Error(`comando no registrado: ${name}`);
  return await fn(...(args ?? []));
}

// --- Protocolo JSON por líneas ----------------------------------------------
const rl = readline.createInterface({ input: process.stdin, terminal: false });
rl.on("line", (line) => {
  if (!line.trim()) return;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    return;
  }
  if (msg.id == null || msg.method == null) return;
  const { id, method, params } = msg;
  Promise.resolve()
    .then(() => {
      if (method === "ping") {
        extensionsDirPath = params?.extensionsDir ?? extensionsDirPath;
        if (params?.vaultDir) vaultDir = params.vaultDir;
        return { pong: true, extension: manifest?.name ?? null };
      }
      if (method === "setCwd") {
        if (params?.vaultDir) vaultDir = params.vaultDir;
        return true;
      }
      if (method === "openText") {
        textMap.set(params.path, String(params.text ?? ""));
        lastOpenPath = params.path;
        return true;
      }
      if (method === "changeText") {
        textMap.set(params.path, String(params.text ?? ""));
        lastOpenPath = params.path;
        return true;
      }
      if (method === "provide") return provideCompletions(params);
      if (method === "provideFormatting") return provideFormatting(params);
      // Vistas de extensiones: árboles y webviews (ver sección "Vistas").
      if (method === "provideTree") return provideTree(params);
      if (method === "provideWebview") return provideWebview(params);
      if (method === "webviewPostMessageToExt") return webviewPostMessageToExt(params);
      // Resolución de UI pendiente (ver pendingUi / resolvePending arriba).
      if (method === "resolveQuickPick") return resolvePending(params.id, params.picked);
      if (method === "resolveMessage") return resolvePending(params.id, params.picked);
      if (method === "resolveInputBox") {
        const entry = pendingUi.get(params.id);
        if (!entry) return false;
        pendingUi.delete(params.id);
        // value null/omitido → undefined (cancelado); string → tal cual.
        entry.resolve(typeof params.value === "string" ? params.value : undefined);
        return true;
      }
      if (method === "load") return loadExtension(params.path);
      if (method === "command") return runCommand(params.name, params.args);
      if (method === "shutdown") {
        notify("log", "ext-host apagándose");
        setTimeout(() => process.exit(0), 50);
        return true;
      }
      throw new Error(`método desconocido: ${method}`);
    })
    .then((result) => respond(id, result))
    .catch((e) => respondError(id, e?.message ?? String(e)));
});

process.on("disconnect", () => process.exit(0));
process.on("uncaughtException", (e) => notify("log", `uncaughtException: ${e?.message ?? e}`));
notify("log", "ext-host listo");
