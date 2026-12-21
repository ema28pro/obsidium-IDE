import * as monaco from "monaco-editor";
import editorWorker from "monaco-editor/editor/editor.worker?worker";
import tsWorker from "monaco-editor/language/typescript/ts.worker?worker";
import jsonWorker from "monaco-editor/language/json/json.worker?worker";
import cssWorker from "monaco-editor/language/css/css.worker?worker";
import htmlWorker from "monaco-editor/language/html/html.worker?worker";
import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import type { LspCompletionItem, LspDiagnostic } from "./api";
import { basename, state } from "./state";
import { icons } from "./icons";

// Monaco = el componente editor real de VSCode (MIT). Cada lenguaje corre en
// su propio Web Worker; los que no listamos caen al worker genérico.
type WorkerCtor = new () => Worker;

const workerMap: Record<string, WorkerCtor> = {
  json: jsonWorker,
  css: cssWorker,
  scss: cssWorker,
  less: cssWorker,
  html: htmlWorker,
  handlebars: htmlWorker,
  razor: htmlWorker,
  typescript: tsWorker,
  javascript: tsWorker,
};

(self as unknown as { MonacoEnvironment: monaco.Environment }).MonacoEnvironment = {
  getWorker(_workerId: string, label: string): Worker {
    return new (workerMap[label] ?? editorWorker)();
  },
};

export interface EditorHooks {
  onActiveChanged: (path: string | null) => void;
  onDirtyChanged: () => void;
}

export interface Tab {
  path: string;
  model: monaco.editor.ITextModel;
  dirty: boolean;
}

/**
 * Autocompletado de wikilinks (patrón Obsidian): al escribir `[[` se ofrecen
 * las notas del vault; al elegir una se inserta `[[nota]]`.
 */
function registerWikiCompletions() {
  monaco.languages.registerCompletionItemProvider("markdown", {
    triggerCharacters: ["["],
    provideCompletionItems(model, position) {
      const line = model.getLineContent(position.lineNumber).slice(0, position.column - 1);
      const match = /\[\[([^\]\[]*)$/.exec(line);
      if (!match) return { suggestions: [] };
      const query = match[1].trim().toLowerCase();
      const files = (state.index?.files ?? []).filter((f) => f.isMd);
      const range = new monaco.Range(
        position.lineNumber,
        position.column - match[1].length,
        position.lineNumber,
        position.column
      );
      const suggestions = files
        .filter(
          (f) =>
            !query ||
            f.stem.toLowerCase().includes(query) ||
            f.path.toLowerCase().includes(query)
        )
        .slice(0, 40)
        .map(
          (f): monaco.languages.CompletionItem => ({
            label: f.stem,
            detail: f.path,
            kind: monaco.languages.CompletionItemKind.File,
            insertText: `${f.stem}]]`,
            range,
          })
        );
      return { suggestions };
    },
  });
}

// ---------------------------------------------------------------------------
// Puente LSP (Rust) ↔ Monaco
// ---------------------------------------------------------------------------

const LSP_LANGS = ["rust", "python", "markdown", "typescript", "javascript"];
const lspChangeTimers = new Map<string, ReturnType<typeof setTimeout>>();
let lspRegistered = false;

/** Id de lenguaje LSP según la extensión. */
export function languageIdFor(path: string): string | null {
  const ext = path.toLowerCase().split(".").pop() ?? "";
  switch (ext) {
    case "rs":
      return "rust";
    case "md":
    case "markdown":
      return "markdown";
    case "py":
    case "pyw":
      return "python";
    case "ts":
    case "tsx":
    case "mts":
      return "typescript";
    case "js":
    case "jsx":
    case "mjs":
    case "cjs":
      return "javascript";
    default:
      return null;
  }
}

function relPathOf(model: monaco.editor.ITextModel): string {
  // Creamos los modelos con Uri.file("/" + ruta relativa).
  return decodeURIComponent(model.uri.path).replace(/^\//, "");
}

function lspKindToMonaco(kind: number | undefined): monaco.languages.CompletionItemKind {
  // Mapeo aproximado LSP → Monaco.
  const map: Record<number, monaco.languages.CompletionItemKind> = {
    1: monaco.languages.CompletionItemKind.Text,
    2: monaco.languages.CompletionItemKind.Method,
    3: monaco.languages.CompletionItemKind.Function,
    4: monaco.languages.CompletionItemKind.Constructor,
    5: monaco.languages.CompletionItemKind.Field,
    6: monaco.languages.CompletionItemKind.Variable,
    7: monaco.languages.CompletionItemKind.Class,
    8: monaco.languages.CompletionItemKind.Interface,
    9: monaco.languages.CompletionItemKind.Module,
    10: monaco.languages.CompletionItemKind.Property,
    11: monaco.languages.CompletionItemKind.Unit,
    12: monaco.languages.CompletionItemKind.Value,
    13: monaco.languages.CompletionItemKind.Enum,
    14: monaco.languages.CompletionItemKind.Keyword,
    15: monaco.languages.CompletionItemKind.Snippet,
    17: monaco.languages.CompletionItemKind.File,
    18: monaco.languages.CompletionItemKind.Reference,
    21: monaco.languages.CompletionItemKind.Constant,
    22: monaco.languages.CompletionItemKind.Struct,
    23: monaco.languages.CompletionItemKind.Event,
    24: monaco.languages.CompletionItemKind.Operator,
  };
  return (kind != null && map[kind]) || monaco.languages.CompletionItemKind.Text;
}

function docToMarkdown(doc: LspCompletionItem["documentation"]): string | undefined {
  if (!doc) return undefined;
  return typeof doc === "string" ? doc : doc.value;
}

/** Aplica diagnósticos LSP como marcadores de Monaco (rojo/amarillo…). */
function applyDiagnostics(payload: { path: string; diagnostics: LspDiagnostic[] }) {
  const model = monaco.editor.getModel(monaco.Uri.file("/" + payload.path));
  if (!model || model.isDisposed()) return;
  const markers: monaco.editor.IMarkerData[] = payload.diagnostics.map((d) => ({
    startLineNumber: d.range.start.line + 1,
    startColumn: d.range.start.character + 1,
    endLineNumber: d.range.end.line + 1,
    endColumn: d.range.end.character + 1,
    message: d.message,
    source: d.source,
    severity:
      d.severity === 1
        ? monaco.MarkerSeverity.Error
        : d.severity === 2
          ? monaco.MarkerSeverity.Warning
          : d.severity === 3
            ? monaco.MarkerSeverity.Info
            : monaco.MarkerSeverity.Hint,
  }));
  monaco.editor.setModelMarkers(model, "lsp", markers);
}

/** Registra (una vez) los proveedores LSP para Monaco. */
function registerLspProviders() {
  if (lspRegistered) return;
  lspRegistered = true;

  for (const lang of LSP_LANGS) {
    monaco.languages.registerCompletionItemProvider(lang, {
      triggerCharacters: [".", ":", "(", "<", '"', "/"],
      async provideCompletionItems(model, position) {
        const path = relPathOf(model);
        const items = await api.lspCompletion(
          path,
          lang,
          position.lineNumber - 1,
          position.column - 1
        );
        // Extensiones activas: sus proveedores se suman a los del LSP.
        const extItems = await api.extProvide(
          path,
          lang,
          position.lineNumber - 1,
          position.column - 1
        );
        return {
          suggestions: [...items, ...extItems].map((item) => {
            const label = typeof item.label === "string" ? item.label : item.label.value;
            return {
              label,
              detail: item.detail,
              documentation: { value: docToMarkdown(item.documentation) ?? "" },
              insertText: item.insertText ?? label,
              sortText: item.sortText,
              filterText: item.filterText,
              kind: lspKindToMonaco(item.kind),
              range: new monaco.Range(
                position.lineNumber,
                position.column,
                position.lineNumber,
                position.column
              ),
            } satisfies monaco.languages.CompletionItem;
          }),
        };
      },
    });

    monaco.languages.registerHoverProvider(lang, {
      async provideHover(model, position) {
        const md = await api.lspHover(
          relPathOf(model),
          lang,
          position.lineNumber - 1,
          position.column - 1
        );
        return md ? { contents: [{ value: md }] } : null;
      },
    });
  }

  // Diagnósticos en vivo publicados por el servidor LSP (Rust → evento).
  void listen<{ path: string; diagnostics: LspDiagnostic[] }>(
    "lsp-diagnostics",
    (ev) => applyDiagnostics(ev.payload)
  );
}

function scheduleLspChange(path: string, model: monaco.editor.ITextModel) {
  const lang = languageIdFor(path);
  if (!lang) return;
  clearTimeout(lspChangeTimers.get(path));
  lspChangeTimers.set(
    path,
    setTimeout(() => {
      if (model.isDisposed()) return;
      const text = model.getValue();
      void api.lspDidChange(path, lang, text);
      void api.extChange(path, text); // extensiones: texto fresco
    }, 700)
  );
}

/**
 * Editor basado en Monaco (el de VSCode) con tabs propias estilo VSCode.
 * Cada archivo es un ITextModel con su URI; los lenguajes se infieren por
 * extensión y los workers dan resaltado/IntelliSense (TS/JS incluido).
 * Además, si hay un servidor LSP instalado (rust-analyzer, marksman,
 * pyright, tsserver), se auto-arranca y sus diagnósticos/completado/hover
 * se inyectan en Monaco.
 */
export class EditorManager {
  editor: monaco.editor.IStandaloneCodeEditor;
  tabs: Tab[] = [];
  active: string | null = null;
  private hooks: EditorHooks;

  constructor(host: HTMLElement, hooks: EditorHooks) {
    this.hooks = hooks;

    const empty = document.createElement("div");
    empty.id = "editor-empty";
    empty.textContent = "Abre un archivo para empezar (Ctrl+P)";
    host.appendChild(empty);

    this.editor = monaco.editor.create(host, {
      theme: "vs-dark", // Dark+ de VSCode (tokens idénticos, filtrados del repo)
      automaticLayout: true,
      wordWrap: "on",
      fontSize: 14,
      fontFamily: "Consolas, 'Cascadia Code', monospace",
      minimap: { enabled: true },
      scrollBeyondLastLine: false,
      renderLineHighlight: "all",
      smoothScrolling: true,
      cursorBlinking: "smooth",
      tabSize: 2,
    });
    this.editor.getDomNode()?.style.setProperty("display", "none");

    registerWikiCompletions();
    registerLspProviders();

    this.editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, () => {
      void this.saveActive();
    });
  }

  private modelUri(path: string): monaco.Uri {
    return monaco.Uri.file("/" + path.replace(/\\/g, "/"));
  }

  async openFile(path: string, line?: number) {
    let tab = this.tabs.find((t) => t.path === path);
    if (!tab) {
      const content = await api.readFile(path);
      const uri = this.modelUri(path);
      const existing = monaco.editor.getModel(uri);
      const model = existing ?? monaco.editor.createModel(content, undefined, uri);
      tab = { path, model, dirty: false };
      model.onDidChangeContent(() => {
        if (!tab || tab.dirty) return;
        tab.dirty = true;
        this.renderTabbar();
        this.hooks.onDirtyChanged();
      });
      // LSP: cambios con debounce (para diagnósticos en vivo)
      model.onDidChangeContent(() => scheduleLspChange(path, model));
      // LSP: notifica apertura y pide diagnósticos ya cacheados.
      const lang = languageIdFor(path);
      if (lang) {
        void api.lspDidOpen(path, lang, content);
        void api.lspDiagnostics(path).then((ds) => {
          if (ds.length) applyDiagnostics({ path, diagnostics: ds });
        });
      }
      // Extension host: comparte el texto del documento con las extensiones.
      void api.extOpen(path, content);
      this.tabs.push(tab);
    }
    this.activate(tab.path, line);
  }

  private activate(path: string, line?: number) {
    const tab = this.tabs.find((t) => t.path === path);
    if (!tab) return;
    this.active = path;

    const empty = document.getElementById("editor-empty");
    if (empty) empty.remove();
    this.editor.getDomNode()?.style.removeProperty("display");
    this.editor.setModel(tab.model);

    if (line != null && line >= 1) {
      this.editor.revealLineInCenter(line);
      this.editor.setPosition({ lineNumber: line, column: 1 });
      this.editor.focus();
    }

    this.renderTabbar();
    this.hooks.onActiveChanged(path);
  }

  closeTab(path: string) {
    const idx = this.tabs.findIndex((t) => t.path === path);
    if (idx < 0) return;
    const [removed] = this.tabs.splice(idx, 1);
    const lang = languageIdFor(path);
    if (lang) void api.lspDidClose(path, lang);
    if (this.active === path) {
      const next = this.tabs[Math.min(idx, this.tabs.length - 1)];
      if (next) {
        this.activate(next.path);
      } else {
        this.active = null;
        this.editor.getDomNode()?.style.setProperty("display", "none");
        this.renderTabbar();
        this.hooks.onActiveChanged(null);
      }
    } else {
      this.renderTabbar();
    }
    if (removed && !removed.model.isDisposed()) removed.model.dispose();
  }

  async saveActive(): Promise<boolean> {
    if (!this.active) return false;
    try {
      const tab = this.tabs.find((t) => t.path === this.active);
      if (!tab) return false;
      await api.saveFile(this.active, tab.model.getValue());
      const lang = languageIdFor(this.active);
      if (lang) void api.lspDidSave(this.active, lang);
      if (tab.dirty) {
        tab.dirty = false;
        this.renderTabbar();
        this.hooks.onDirtyChanged();
      }
      return true;
    } catch (e) {
      alert(`Error al guardar: ${e}`);
      return false;
    }
  }

  /** Nombre de nota estilo Obsidian del tab activo (para [[wikilinks]]). */
  activeName(): string | null {
    if (!this.active) return null;
    const f = state.index?.files.find((f) => f.path === this.active);
    return f ? f.stem : basename(this.active);
  }

  renderTabbar() {
    const bar = document.getElementById("tabbar");
    if (!bar) return;
    bar.innerHTML = "";
    let dragIndex = -1;
    this.tabs.forEach((tab, idx) => {
      const el = document.createElement("div");
      el.className = "tab" + (tab.path === this.active ? " active" : "");
      el.draggable = true;
      el.innerHTML = `${icons.file}<span>${basename(tab.path)}</span>${
        tab.dirty ? '<span class="dirty">●</span>' : ""
      }<button class="close" title="Cerrar">✕</button>`;
      el.addEventListener("click", (ev) => {
        if ((ev.target as HTMLElement).closest(".close")) return;
        void this.openFile(tab.path);
      });
      el.addEventListener("mousedown", (ev) => {
        if (ev.button === 1) {
          ev.preventDefault();
          this.closeTab(tab.path);
        }
      });
      el.querySelector(".close")?.addEventListener("click", () => this.closeTab(tab.path));

      // Drag & drop de tabs (comportamiento VSCode: suelta en la mitad
      // izquierda/derecha del tab destino para insertar antes/después).
      el.addEventListener("dragstart", (ev) => {
        dragIndex = idx;
        ev.dataTransfer?.setData("text/plain", tab.path);
      });
      el.addEventListener("dragover", (ev) => ev.preventDefault());
      el.addEventListener("drop", (ev) => {
        ev.preventDefault();
        if (dragIndex < 0 || dragIndex === idx) return;
        const rect = el.getBoundingClientRect();
        const after = ev.clientX - rect.left > rect.width / 2;
        const [moved] = this.tabs.splice(dragIndex, 1);
        let target = idx > dragIndex ? idx - 1 : idx;
        if (after) target += 1;
        this.tabs.splice(target, 0, moved);
        this.renderTabbar();
      });

      bar.appendChild(el);
    });
  }
}
