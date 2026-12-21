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
    showInformationMessage: (msg) => {
      notify("window_message", { kind: "info", message: String(msg) });
      return Promise.resolve(undefined);
    },
    showWarningMessage: (msg) => {
      notify("window_message", { kind: "warning", message: String(msg) });
      return Promise.resolve(undefined);
    },
    showErrorMessage: (msg) => {
      notify("window_message", { kind: "error", message: String(msg) });
      return Promise.resolve(undefined);
    },
    createOutputChannel: (name) => ({
      name,
      appendLine: (l) => notify("log", `[${name}] ${l}`),
      append: (l) => notify("log", `[${name}] ${l}`),
      show: () => {},
      dispose: () => {},
    }),
    activeTextEditor: null,
  },
  workspace: {
    workspaceFolders: [],
    getConfiguration: () => ({ get: () => undefined, has: () => false }),
    onDidSaveTextDocument: () => ({ dispose() {} }),
    openTextDocument: async () => {
      throw new Error("workspace.openTextDocument no está implementado todavía");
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
// Texto de los documentos abiertos (lo envía el núcleo Rust).
const textMap = new Map();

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
const SUPPORTED_CONTRIBS = new Set(["commands", "languages", "keybindings", "configuration", "snippets"]);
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
        return true;
      }
      if (method === "changeText") {
        textMap.set(params.path, String(params.text ?? ""));
        return true;
      }
      if (method === "provide") return provideCompletions(params);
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
