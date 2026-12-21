import * as monaco from "monaco-editor";
import editorWorker from "monaco-editor/editor/editor.worker?worker";
import tsWorker from "monaco-editor/language/typescript/ts.worker?worker";
import jsonWorker from "monaco-editor/language/json/json.worker?worker";
import cssWorker from "monaco-editor/language/css/css.worker?worker";
import htmlWorker from "monaco-editor/language/html/html.worker?worker";
import { api } from "./api";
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

/**
 * Editor basado en Monaco (el de VSCode) con tabs propias estilo VSCode.
 * Cada archivo es un ITextModel con su URI; los lenguajes se infieren por
 * extensión y los workers dan resaltado/IntelliSense (TS/JS incluido).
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
      theme: "vs-dark",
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
    for (const tab of this.tabs) {
      const el = document.createElement("div");
      el.className = "tab" + (tab.path === this.active ? " active" : "");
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
      bar.appendChild(el);
    }
  }
}
