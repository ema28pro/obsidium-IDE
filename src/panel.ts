import { api } from "./api";
import { convertFileSrc } from "@tauri-apps/api/core";
import { openByLink, state } from "./state";

export type RPMode = "preview" | "outline" | "backlinks";

export interface PanelHooks {
  openFile: (path: string, line?: number) => void;
  getActive: () => string | null;
}

export interface RightPanel {
  refresh: () => Promise<void>;
  setMode: (mode: RPMode) => void;
  mode: RPMode;
}

export function initRightPanel(hooks: PanelHooks): RightPanel {
  let mode: RPMode = "preview";
  const tabsEl = document.getElementById("rp-tabs")!;
  const body = document.getElementById("rp-body")!;

  tabsEl.querySelectorAll<HTMLButtonElement>(".rp-btn").forEach((btn) => {
    btn.addEventListener("click", () => setMode(btn.dataset.rp as RPMode));
  });

  function setMode(m: RPMode) {
    mode = m;
    tabsEl
      .querySelectorAll<HTMLButtonElement>(".rp-btn")
      .forEach((b) => b.classList.toggle("active", b.dataset.rp === m));
    void refresh();
  }

  async function refresh() {
    if (document.getElementById("rightpanel")!.classList.contains("hidden")) return;
    const path = hooks.getActive();
    if (!path) {
      body.innerHTML = '<div class="rp-empty">Abre una nota para verlo aquí.</div>';
      return;
    }
    if (mode === "preview") await refreshPreview(path);
    else if (mode === "outline") refreshOutline(path);
    else refreshBacklinks(path);
  }

  async function refreshPreview(path: string) {
    const file = state.index?.files.find((f) => f.path === path);
    if (!file?.isMd) {
      body.innerHTML =
        '<div class="rp-empty">La vista previa solo está disponible para notas Markdown.</div>';
      return;
    }
    body.innerHTML = '<div class="rp-loading">Renderizando…</div>';
    let html: string;
    try {
      html = await api.renderMarkdown(path);
    } catch (e) {
      body.innerHTML = `<div class="rp-empty">Error: ${e}</div>`;
      return;
    }
    body.innerHTML = `<div class="md-preview">${html}</div>`;

    // Imágenes incrustadas: conectamos data-embed con el asset protocol
    // de Tauri para cargar el archivo real desde el disco.
    body.querySelectorAll<HTMLImageElement>("img[data-embed]").forEach((img) => {
      const rel = decodeURIComponent(img.dataset.embed ?? "");
      if (rel && state.root) {
        img.src = convertFileSrc(`${state.root}/${rel}`);
        img.loading = "lazy";
      }
    });

    // Interceptamos los enlaces generados por el backend (wikilinks y .md).
    body.querySelectorAll<HTMLAnchorElement>("a").forEach((a) => {
      const href = a.getAttribute("href") ?? "";
      if (href.startsWith("rusteditor://")) {
        a.addEventListener("click", (ev) => {
          ev.preventDefault();
          void handleLink(href, path);
        });
      }
    });
  }

  async function handleLink(href: string, from: string) {
    let url: URL;
    try {
      url = new URL(href);
    } catch {
      return;
    }
    const target = url.searchParams.get("target") ?? "";
    const missing = url.searchParams.get("missing") === "1";
    const isMd = url.searchParams.get("md") === "1";
    await openByLink(target, missing, isMd, from, hooks.openFile);
    void refresh();
  }

  function refreshOutline(path: string) {
    const file = state.index?.files.find((f) => f.path === path);
    const headings = file?.headings ?? [];
    if (headings.length === 0) {
      body.innerHTML = '<div class="rp-empty">Esta nota no tiene encabezados.</div>';
      return;
    }
    const items = headings
      .map(
        (h) =>
          `<div class="outline-item" data-line="${h.line}" style="padding-left:${4 + (h.level - 1) * 14}px">
            <span class="h">H${h.level}</span><span>${escapeHtml(h.text)}</span>
          </div>`
      )
      .join("");
    body.innerHTML = items;
    body.querySelectorAll<HTMLElement>(".outline-item").forEach((el) => {
      el.addEventListener("click", () => {
        hooks.openFile(path, Number(el.dataset.line));
      });
    });
  }

  function refreshBacklinks(path: string) {
    const links = state.index?.backlinks[path] ?? [];
    if (links.length === 0) {
      body.innerHTML =
        '<div class="rp-empty">Ninguna nota enlaza aquí todavía.<br>Enlaza con <code>[[nombre]]</code>.</div>';
      return;
    }
    const items = links
      .map(
        (bl) =>
          `<div class="bl-item">
            <div class="bl-source" data-path="${bl.source}">${bl.source}</div>
            <div class="bl-context">${escapeHtml(bl.context) || "&nbsp;"}</div>
          </div>`
      )
      .join("");
    body.innerHTML = items;
    body.querySelectorAll<HTMLElement>(".bl-source").forEach((el) => {
      el.addEventListener("click", () => hooks.openFile(el.dataset.path!));
    });
  }

  return { refresh, setMode, get mode() { return mode; } };
}

function escapeHtml(s: string): string {
  return s
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}
