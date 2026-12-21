import { EditorState, Compartment } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import type { ViewUpdate } from "@codemirror/view";
import { basicSetup } from "codemirror";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { languages } from "@codemirror/language-data";
import { LanguageDescription } from "@codemirror/language";
import { autocompletion } from "@codemirror/autocomplete";
import type { CompletionContext } from "@codemirror/autocomplete";
import { oneDark } from "@codemirror/theme-one-dark";
import { api } from "./api";
import { basename, state } from "./state";
import { icons } from "./icons";

/**
 * Autocompletado de wikilinks (patrón Obsidian/Silica): al escribir `[[`
 * se ofrecen las notas del vault; al elegir una se inserta `[[nota]]`.
 */
function wikiCompletions(context: CompletionContext) {
  const before = context.matchBefore(/\[\[([^\]\[]*)$/);
  if (!before) return null;
  const query = before.text.slice(2).trim().toLowerCase();
  const files = (state.index?.files ?? []).filter((f) => f.isMd);
  const options = files
    .filter(
      (f) =>
        !query ||
        f.stem.toLowerCase().includes(query) ||
        f.path.toLowerCase().includes(query)
    )
    .slice(0, 40)
    .map((f) => ({
      label: f.stem,
      detail: f.path,
      apply: `${f.stem}]]`,
      type: "text",
    }));
  if (options.length === 0) return null;
  return { from: before.from + 2, options, validFor: /^[^\]\[]*$/ };
}

/**
 * Extensiones de lenguaje según el tipo de archivo:
 * - .md: Markdown con bloques de código resaltados (JS, Python, Rust, …)
 * - resto: resaltado del lenguaje correspondiente via language-data
 *   (TS/JS, Python, Rust, C/C++, JSON, HTML/CSS, TOML, YAML, …)
 */
async function langExtensionsFor(path: string): Promise<any[]> {
  const lower = path.toLowerCase();
  if (lower.endsWith(".md") || lower.endsWith(".markdown")) {
    return [markdown({ base: markdownLanguage, codeLanguages: languages })];
  }
  try {
    const desc = LanguageDescription.matchFilename(languages, lower);
    if (desc) {
      const support = await desc.load();
      return [support.extension];
    }
  } catch {
    // lenguaje desconocido: texto plano
  }
  return [];
}

export interface Tab {
  path: string;
  state: EditorState;
  dirty: boolean;
}

export interface EditorHooks {
  onActiveChanged: (path: string | null) => void;
  onDirtyChanged: () => void;
}

/** Tema oscuro estilo VSCode sobre One Dark. */
const vscodeTheme = EditorView.theme(
  {
    "&": { color: "#d4d4d4", backgroundColor: "#1e1e1e" },
    ".cm-content": { caretColor: "#aeafad" },
    "&.cm-focused": { outline: "none" },
    ".cm-gutters": {
      backgroundColor: "#1e1e1e",
      color: "#858585",
      border: "none",
    },
    ".cm-activeLine": { backgroundColor: "#2a2a2a" },
    ".cm-activeLineGutter": { backgroundColor: "#2a2a2a", color: "#c6c6c6" },
    ".cm-selectionBackground, &.cm-focused .cm-selectionBackground": {
      backgroundColor: "#264f78",
    },
    ".cm-scroller": { fontFamily: "Consolas, 'Cascadia Code', monospace" },
  },
  { dark: true }
);

export class EditorManager {
  view: EditorView;
  tabs: Tab[] = [];
  active: string | null = null;
  private hooks: EditorHooks;

  constructor(host: HTMLElement, hooks: EditorHooks) {
    this.hooks = hooks;
    const empty = document.createElement("div");
    empty.id = "editor-empty";
    empty.textContent = "Abre una nota para empezar (Ctrl+P)";
    host.appendChild(empty);

    this.view = new EditorView({
      parent: host,
      state: EditorState.create({ doc: "", extensions: this.extensions() }),
    });
    this.view.dom.style.display = "none";
  }

  private extensions(): any[] {
    const self = this;
    return [
      basicSetup,
      EditorView.lineWrapping,
      autocompletion({ override: [wikiCompletions] }),
      oneDark,
      vscodeTheme,
      EditorView.updateListener.of((v: ViewUpdate) => {
        if (!v.docChanged) return;
        const tab = self.tabs.find((t) => t.path === self.active);
        if (tab && !tab.dirty) {
          tab.dirty = true;
          self.renderTabbar();
          self.hooks.onDirtyChanged();
        }
      }),
      keymap.of([
        {
          key: "Mod-s",
          preventDefault: true,
          run: () => {
            void self.saveActive();
            return true;
          },
        },
      ]),
    ];
  }

  async openFile(path: string, line?: number) {
    let tab = this.tabs.find((t) => t.path === path);
    if (!tab) {
      const [content, lang] = await Promise.all([api.readFile(path), langExtensionsFor(path)]);
      const st = EditorState.create({
        doc: content,
        extensions: [...this.extensions(), ...lang],
      });
      tab = { path, state: st, dirty: false };
      this.tabs.push(tab);
    }
    this.activate(tab.path, line);
  }

  private activate(path: string, line?: number) {
    // Congela el estado del tab saliente.
    const current = this.tabs.find((t) => t.path === this.active);
    if (current) current.state = this.view.state;

    this.active = path;
    const tab = this.tabs.find((t) => t.path === path);
    if (!tab) return;

    const empty = document.getElementById("editor-empty");
    if (empty) empty.remove();
    this.view.dom.style.display = "";
    this.view.setState(tab.state);

    if (line != null && line >= 1) {
      const doc = this.view.state.doc;
      const l = Math.min(line, doc.lines);
      const pos = doc.line(l).from;
      this.view.dispatch({
        selection: { anchor: pos },
        effects: EditorView.scrollIntoView(pos, { y: "center" }),
      });
      this.view.focus();
    }

    this.renderTabbar();
    this.hooks.onActiveChanged(path);
  }

  closeTab(path: string) {
    const idx = this.tabs.findIndex((t) => t.path === path);
    if (idx < 0) return;
    this.tabs.splice(idx, 1);
    if (this.active === path) {
      const next = this.tabs[Math.min(idx, this.tabs.length - 1)];
      if (next) {
        this.activate(next.path);
      } else {
        this.active = null;
        this.view.dom.style.display = "none";
        this.renderTabbar();
        this.hooks.onActiveChanged(null);
      }
    } else {
      this.renderTabbar();
    }
  }

  async saveActive(): Promise<boolean> {
    if (!this.active) return false;
    try {
      const content = this.view.state.doc.toString();
      await api.saveFile(this.active, content);
      const tab = this.tabs.find((t) => t.path === this.active);
      if (tab && tab.dirty) {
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
