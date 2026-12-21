// ---------------------------------------------------------------------------
// Modos de edición de Markdown (estilo Obsidian): editar ⇄ vista previa.
// La vista previa la renderiza Rust (pulldown-cmark) y se muestra en lugar
// del editor cuando la nota activa está en modo "preview". Ctrl+E alterna.
// ---------------------------------------------------------------------------

import { listen } from "@tauri-apps/api/event";
import { convertFileSrc } from "@tauri-apps/api/core";
import { api } from "./api";
import { findFile, openByLink, state } from "./state";

export type MarkdownMode = "edit" | "preview";

export interface MarkdownModeHooks {
  getActive: () => string | null;
  openFile: (path: string) => void;
}

// Modo por nota (sobrevive al cambio de tab).
const modes = new Map<string, MarkdownMode>();

let hooks: MarkdownModeHooks = { getActive: () => null, openFile: () => {} };
let previewHost: HTMLDivElement | null = null;
let currentPath: string | null = null;
let bound = false;

function isMarkdown(path: string | null): boolean {
  if (!path) return false;
  const f = findFile(path);
  return f ? f.isMd : /\.(md|markdown)$/i.test(path);
}

/** Modo actual de la nota activa ("edit" si es la primera vez). */
export function getMarkdownMode(path: string | null): MarkdownMode {
  if (!path) return "edit";
  return modes.get(path) ?? "edit";
}

function ensureDom(): HTMLDivElement {
  if (previewHost) return previewHost;
  const host = document.getElementById("editor-host")!;
  previewHost = document.createElement("div");
  previewHost.id = "md-preview-host";
  previewHost.className = "hidden";
  host.appendChild(previewHost);
  return previewHost;
}

/** Intercepta wikilinks/md-links e imágenes del HTML renderizado por Rust. */
function wireLinks(container: HTMLDivElement, fromPath: string) {
  container.querySelectorAll<HTMLImageElement>("img[data-embed]").forEach((img) => {
    const rel = decodeURIComponent(img.dataset.embed ?? "");
    if (rel && state.root) {
      img.src = convertFileSrc(`${state.root}/${rel}`);
      img.loading = "lazy";
    }
  });
  container.querySelectorAll<HTMLAnchorElement>("a").forEach((a) => {
    const href = a.getAttribute("href") ?? "";
    if (href.startsWith("rusteditor://")) {
      a.addEventListener("click", (ev) => {
        ev.preventDefault();
        void (async () => {
          let url: URL;
          try {
            url = new URL(href);
          } catch {
            return;
          }
          const target = url.searchParams.get("target") ?? "";
          const missing = url.searchParams.get("missing") === "1";
          const isMd = url.searchParams.get("md") === "1";
          // Un link seguido deja la nota destino en modo edición.
          modes.set(target, "edit");
          await openByLink(target, missing, isMd, fromPath, hooks.openFile);
        })();
      });
    }
  });
}

/** Aplica el modo de la nota activa al DOM (muestra editor o preview). */
export async function applyMarkdownMode(path: string | null) {
  currentPath = path;
  const host = ensureDom();
  const editorDom = document.getElementById("editor-host");
  const mode = getMarkdownMode(path);

  updateButton(mode, isMarkdown(path));

  if (mode === "edit" || !isMarkdown(path) || !path) {
    host.classList.add("hidden");
    editorDom?.classList.remove("md-preview-active");
    return;
  }

  editorDom?.classList.add("md-preview-active");
  host.classList.remove("hidden");
  host.innerHTML = '<div class="rp-loading">Renderizando…</div>';
  try {
    const html = await api.renderMarkdown(path);
    if (currentPath !== path) return; // el tab cambió mientras renderizaba
    host.innerHTML = `<div class="md-preview">${html}</div>`;
    wireLinks(host, path);
  } catch (e) {
    if (currentPath === path) host.innerHTML = `<div class="rp-empty">Error: ${e}</div>`;
  }
}

/** Alterna el modo de la nota activa y devuelve el nuevo modo. */
export async function toggleMarkdownMode(): Promise<MarkdownMode | null> {
  const path = hooks.getActive();
  if (!path || !isMarkdown(path)) return null;
  const next: MarkdownMode = getMarkdownMode(path) === "edit" ? "preview" : "edit";
  modes.set(path, next);
  await applyMarkdownMode(path);
  return next;
}

function updateButton(mode: MarkdownMode, isMd: boolean) {
  const btn = document.getElementById("btn-md-mode");
  if (!btn) return;
  // Contextual: solo visible cuando la nota activa es Markdown.
  btn.classList.toggle("hidden", !isMd);
  btn.classList.toggle("on", mode === "preview");
  btn.textContent = mode === "preview" ? "📝" : "👁";
  btn.title = isMd
    ? mode === "preview"
      ? "Volver a edición (Ctrl+E)"
      : "Vista previa (Ctrl+E)"
    : "Vista previa (solo archivos .md)";
}

export function getMarkdownModes(): Record<string, MarkdownMode> {
  return Object.fromEntries(modes.entries());
}

export function setMarkdownModeFor(path: string, mode: MarkdownMode) {
  modes.set(path, mode);
}

/** Botón, Ctrl+E y listeners globales; llamar una vez desde main.ts. */
export function initMarkdownModes(h: MarkdownModeHooks) {
  if (bound) return;
  bound = true;
  hooks = h;

  document.getElementById("btn-md-mode")?.addEventListener("click", () => {
    void toggleMarkdownMode();
  });

  window.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "e") {
      const tag = (e.target as HTMLElement)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA") return;
      e.preventDefault();
      void toggleMarkdownMode();
    }
  });

  // Reindexado del vault: refresca la preview si está activa.
  void listen("vault-changed", () => {
    const active = hooks.getActive();
    if (getMarkdownMode(active) === "preview") void applyMarkdownMode(active);
  });
}

/** Actualiza botón y DOM tras un cambio de tab (llamar en onActiveChanged). */
export function syncMarkdownMode(path: string | null) {
  void applyMarkdownMode(path);
}
