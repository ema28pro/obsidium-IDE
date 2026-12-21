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
//
// Notificaciones (sin id):
//   log, diagnostics, provider_registered,
//   theme { name, colors }                                    (tema declarado)
//   window_message { id?, kind, message, items }              (UI pendiente)
//   window_quickpick { id, items, placeHolder?, ... }         (UI pendiente)
//   window_inputbox { id, placeholder?, value?, ... }         (UI pendiente)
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
  EventEmitter: class {
    on() {}
    fire() {}
    dispose() {}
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
const SUPPORTED_CONTRIBS = new Set(["commands", "languages", "keybindings", "configuration", "snippets", "themes"]);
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
    notify("theme", { name: first.label ?? data.name ?? manifest.name, colors });
    notify("log", `tema cargado: ${first.label ?? data.name ?? manifest.name} (${Object.keys(colors).length} colores)`);
  } catch (e) {
    notify("log", `error leyendo el tema: ${e?.message ?? e}`);
  }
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
        return { pong: true, extension: manifest?.name ?? null };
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
