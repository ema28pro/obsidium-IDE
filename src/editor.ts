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
import { togglePanel } from "./bottompanel";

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


// ---------------------------------------------------------------------------
// Puente LSP (Rust) â†” Monaco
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

/** Convierte una ruta absoluta (fsPath de una extensión) a ruta relativa al vault. */
export function toRelPath(absPath: string): string | null {
  const root = state.root;
  if (!root) return null;
  const norm = (p: string) => p.replace(/\\/g, "/").toLowerCase();
  const rootN = norm(root);
  let p = norm(absPath);
  if (!p.startsWith(rootN)) return null;
  let rel = absPath.replace(/\\/g, "/").slice(root.length + 1);
  return rel.replace(/^\//, "");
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

    // Formateadores de extensiones (vscode.languages.registerDocumentFormattingEditProvider
    // → provideFormatting en el extension host) — ediciones TextEdit reales.
    monaco.languages.registerDocumentFormattingEditProvider(lang, {
      async provideDocumentFormattingEdits(model) {
        const result = (await api.extRequest("provideFormatting", {
          path: relPathOf(model),
          language: lang,
        })) as Array<{
          range: { start: { line: number; character: number }; end: { line: number; character: number } };
          newText: string;
        }> | null;
        if (!Array.isArray(result)) return [];
        return result.map((e) => ({
          range: new monaco.Range(
            e.range.start.line + 1,
            e.range.start.character + 1,
            e.range.end.line + 1,
            e.range.end.character + 1
          ),
          text: e.newText,
        }));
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
  private host: HTMLElement;
  private pane1: HTMLElement;
  private pane2: HTMLElement | null = null;
  /** Segunda instancia de Monaco para la columna derecha del split. */
  secondEditor: monaco.editor.IStandaloneCodeEditor | null = null;
  /** Tab activo de la columna derecha. */
  private col2Active: string | null = null;
  /** Columna de activación de cada tab (por defecto 1). */
  private tabCol = new Map<string, 1 | 2>();
  /** Última columna con el foco: los archivos nuevos se abren ahí. */
  private focusCol: 1 | 2 = 1;

  constructor(host: HTMLElement, hooks: EditorHooks) {
    this.hooks = hooks;
    this.host = host;

    // Cada columna del editor vive en su propio "pane" (contenedor relativo);
    // el split añade pane-2 y #editor-host pasa a repartir el ancho.
    this.pane1 = document.createElement("div");
    this.pane1.className = "editor-pane";
    this.pane1.id = "pane-1";
    host.appendChild(this.pane1);

    const empty = document.createElement("div");
    empty.id = "editor-empty";
    empty.textContent = "Abre un archivo para empezar (Ctrl+P)";
    this.pane1.appendChild(empty);

    this.editor = monaco.editor.create(this.pane1, EditorManager.editorOptions());
    this.editor.getDomNode()?.style.setProperty("display", "none");

    registerLspProviders();

    this.editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, () => {
      void this.saveActive();
    });
    // Formatear documento (Shift+Alt+F) usando los proveedores LSP/extensiones.
    this.editor.addCommand(
      monaco.KeyMod.Shift | monaco.KeyMod.Alt | monaco.KeyCode.KeyF,
      () => this.editor.getAction("editor.action.formatDocument")?.run()
    );
    // Ctrl+J dentro del editor: panel inferior (fuera lo captura window)
    this.editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyJ, () => togglePanel());
    this.editor.onDidFocusEditorText(() => (this.focusCol = 1));
  }

  /** Opciones compartidas por las dos instancias de Monaco. */
  private static editorOptions(): monaco.editor.IStandaloneEditorConstructionOptions {
    return {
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
    };
  }

  private modelUri(path: string): monaco.Uri {
    return monaco.Uri.file("/" + path.replace(/\\/g, "/"));
  }

  /** Snapshot de sesión (tabs por columna, activa, split) para persistir. */
  snapshotSession(): Array<{ path: string; col: 1 | 2 }> {
    return this.tabs.map((t) => ({
      path: t.path,
      col: (this.tabCol.get(t.path) ?? 1) as 1 | 2,
    }));
  }

  /** Abre un archivo directamente en una columna (restauración de sesión). */
  async openFileIn(path: string, col: 1 | 2, line?: number) {
    await this.openFile(path, line);
    this.tabCol.set(path, col);
    if (col === 2 && this.secondEditor) this.activateIn(path, 2);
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

  /**
   * Activa un tab en la columna indicada (1 = izquierda, 2 = derecha del
   * split). Si no hay split, la columna 2 cae a la única existente.
   */
  private activateIn(path: string, col: 1 | 2, line?: number) {
    const tab = this.tabs.find((t) => t.path === path);
    if (!tab) return;
    // Sin split, cualquier activación cae a la columna 1.
    const effCol: 1 | 2 = col === 2 && this.secondEditor ? 2 : 1;
    this.tabCol.set(path, effCol);

    const empty = document.getElementById("editor-empty");
    if (empty) empty.remove();

    if (col === 2 && this.secondEditor) {
      this.secondEditor.getDomNode()?.style.removeProperty("display");
      this.secondEditor.updateOptions({ readOnly: false });
      this.hidePanePlaceholder(2);
      this.secondEditor.setModel(tab.model);
      this.col2Active = path;
      if (line != null && line >= 1) {
        this.secondEditor.revealLineInCenter(line);
        this.secondEditor.setPosition({ lineNumber: line, column: 1 });
        this.secondEditor.focus();
      }
    } else {
      this.active = path;
      this.editor.getDomNode()?.style.removeProperty("display");
      this.editor.setModel(tab.model);
      if (line != null && line >= 1) {
        this.editor.revealLineInCenter(line);
        this.editor.setPosition({ lineNumber: line, column: 1 });
        this.editor.focus();
      }
      this.hooks.onActiveChanged(path);
    }
    this.renderTabbar();
  }

  private activate(path: string, line?: number) {
    // Un archivo nuevo se abre en la columna con el foco (como VSCode).
    this.activateIn(path, this.tabCol.get(path) ?? this.focusCol, line);
  }

  closeTab(path: string) {
    const idx = this.tabs.findIndex((t) => t.path === path);
    if (idx < 0) return;
    const [removed] = this.tabs.splice(idx, 1);
    this.tabCol.delete(path);
    const lang = languageIdFor(path);
    if (lang) void api.lspDidClose(path, lang);

    // La columna 2 salta al siguiente tab asignado a ella, si lo hay.
    if (this.col2Active === path) {
      const next2 = this.tabs.find((t) => (this.tabCol.get(t.path) ?? 1) === 2);
      if (next2 && this.secondEditor) {
        this.secondEditor.updateOptions({ readOnly: false });
        this.hidePanePlaceholder(2);
        this.secondEditor.setModel(next2.model);
        this.col2Active = next2.path;
      } else {
        this.col2Active = null;
        this.secondEditor?.setModel(null);
        this.secondEditor?.updateOptions({ readOnly: true });
        this.showPanePlaceholder(2);
      }
    }

    if (this.active === path) {
      const next = this.tabs[Math.min(idx, this.tabs.length - 1)];
      if (next) {
        this.activateIn(next.path, 1);
      } else {
        this.active = null;
        this.editor.getDomNode()?.style.setProperty("display", "none");
        this.renderTabbar();
        this.hooks.onActiveChanged(null);
      }
    } else {
      this.renderTabbar();
    }
    if (removed) {
      // El modelo puede estar mostrado también en la columna 2 del split.
      if (this.secondEditor?.getModel() === removed.model) this.secondEditor.setModel(null);
      if (!removed.model.isDisposed()) removed.model.dispose();
    }
  }

  async saveActive(): Promise<boolean> {
    return this.savePath(this.active);
  }

  /** Guarda el tab de la ruta dada (columna 1 o 2 del split). */
  async savePath(path: string | null): Promise<boolean> {
    if (!path) return false;
    try {
      const tab = this.tabs.find((t) => t.path === path);
      if (!tab) return false;
      await api.saveFile(path, tab.model.getValue());
      const lang = languageIdFor(path);
      if (lang) void api.lspDidSave(path, lang);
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

  /**
   * Aplica un WorkspaceEdit de una extensión: si el archivo está abierto
   * edita el modelo; si no, lee-modifica-guarda en disco.
   */
  async applyWorkspaceEdits(
    edits: Array<{ path: string; range: { start: { line: number; character: number }; end: { line: number; character: number } }; newText: string }>
  ): Promise<void> {
    for (const e of edits) {
      const rel = toRelPath(e.path);
      if (!rel) continue;
      const model = monaco.editor.getModel(monaco.Uri.file("/" + rel));
      const range = new monaco.Range(
        e.range.start.line + 1,
        e.range.start.character + 1,
        e.range.end.line + 1,
        e.range.end.character + 1
      );
      if (model && !model.isDisposed()) {
        model.pushEditOperations([], [{ range, text: e.newText }], () => null);
        const tab = this.tabs.find((t) => t.path === rel);
        if (tab && !tab.dirty) {
          tab.dirty = true;
          this.renderTabbar();
          this.hooks.onDirtyChanged();
        }
      } else {
        try {
          const text = await api.readFile(rel);
          const doc = monaco.editor.createModel(text, undefined, monaco.Uri.file("/" + rel));
          doc.pushEditOperations([], [{ range, text: e.newText }], () => null);
          await api.saveFile(rel, doc.getValue());
          doc.dispose();
        } catch {
          // archivo fuera del vault o inaccesible: se ignora
        }
      }
    }
  }

  // ---------------------------------------------------------------------------
  // Split view (estilo VSCode): dos columnas con pestañas activas por columna
  // ---------------------------------------------------------------------------

  /** ¿Hay dos columnas de editor? */
  isSplit(): boolean {
    return this.secondEditor != null;
  }

  /** Alterna entre 1 y 2 columnas. */
  toggleSplit() {
    if (this.secondEditor) this.unsplitEditor();
    else this.splitEditor();
  }

  /** Placeholder de columna vacía (no editable hasta que un tab la habite). */
  private showPanePlaceholder(col: 1 | 2): void {
    const pane = col === 2 ? this.pane2 : null;
    if (!pane) return;
    let ph = pane.querySelector<HTMLDivElement>(".pane-placeholder");
    if (!ph) {
      ph = document.createElement("div");
      ph.className = "pane-placeholder";
      ph.textContent = "Abre un archivo en esta columna (Ctrl+P)";
      pane.appendChild(ph);
    }
    ph.classList.remove("hidden");
  }

  private hidePanePlaceholder(col: 1 | 2): void {
    this.pane2?.querySelector(".pane-placeholder")?.classList.add("hidden");
  }

  /** Divide el área del editor: la nota activa se abre a la derecha. */
  splitEditor() {    if (this.secondEditor) return;
    this.host.classList.add("split");
    this.pane2 = document.createElement("div");
    this.pane2.className = "editor-pane";
    this.pane2.id = "pane-2";
    this.host.appendChild(this.pane2);

    // Segunda instancia de Monaco independiente (comparte los ITextModel).
    this.secondEditor = monaco.editor.create(this.pane2, {
      ...EditorManager.editorOptions(),
      readOnly: true, // sin tab asignado: la columna no es editable
      placeholder: "Abre un archivo en esta columna (arrastra un tab o divide)",
    });
    this.showPanePlaceholder(2);
    this.secondEditor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, () => {
      void this.savePath(this.col2Active);
    });
    this.secondEditor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyJ, () => togglePanel());
    this.secondEditor.onDidFocusEditorText(() => (this.focusCol = 2));

    // La nota activa pasa a la columna derecha (comportamiento "Split in two").
    if (this.active) this.activateIn(this.active, 2);
    this.renderTabbar();
  }

  /** Vuelve a 1 columna: cierra la segunda instancia de Monaco. */
  unsplitEditor() {
    if (!this.secondEditor) return;
    this.secondEditor.dispose();
    this.secondEditor = null;
    this.pane2?.remove();
    this.pane2 = null;
    this.col2Active = null;
    this.host.classList.remove("split");
    // Todos los tabs vuelven a la columna 1.
    this.tabCol.clear();
    this.focusCol = 1;
    this.renderTabbar();
    this.editor.focus();
  }

  renderTabbar() {
    const bar = document.getElementById("tabbar");
    if (!bar) return;
    bar.innerHTML = "";
    let dragIndex = -1;
    this.tabs.forEach((tab, idx) => {
      const col = this.tabCol.get(tab.path) ?? 1;
      const isActive =
        tab.path === this.active || (!!this.secondEditor && tab.path === this.col2Active);
      const el = document.createElement("div");
      el.className =
        "tab" +
        (isActive ? " active" : "") +
        (col === 2 && this.secondEditor ? " col2" : "");
      el.title = col === 2 && this.secondEditor ? `${basename(tab.path)} — columna 2` : basename(tab.path);
      el.draggable = true;
      el.innerHTML = `${icons.file}<span>${basename(tab.path)}</span>${
        tab.dirty ? '<span class="dirty">â—</span>' : ""
      }<button class="close" title="Cerrar">âœ•</button>`;
      el.addEventListener("click", (ev) => {
        if ((ev.target as HTMLElement).closest(".close")) return;
        // Un tab se activa en SU columna actual (una pestaña activa por columna).
        void this.activateIn(tab.path, col);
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
