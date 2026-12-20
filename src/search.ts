import { api } from "./api";
import type { SearchMatch } from "./api";

export interface SearchHooks {
  openFile: (path: string, line?: number) => void;
}

export function initSearchPanel(hooks: SearchHooks) {
  const input = document.getElementById("search-input") as HTMLInputElement;
  const cs = document.getElementById("search-cs") as HTMLInputElement;
  const results = document.getElementById("search-results")!;
  let timer: ReturnType<typeof setTimeout> | undefined;

  input.addEventListener("input", () => {
    clearTimeout(timer);
    timer = setTimeout(() => void run(), 250);
  });
  cs.addEventListener("change", () => void run());

  async function run() {
    const query = input.value.trim();
    if (!query) {
      results.innerHTML = "";
      return;
    }
    let matches: SearchMatch[];
    try {
      matches = await api.search(query, cs.checked, 300);
    } catch {
      return;
    }
    if (query !== input.value.trim()) return; // quedó obsoleto

    if (matches.length === 0) {
      results.innerHTML = '<div class="sr-empty">Sin resultados.</div>';
      return;
    }

    // Agrupa por archivo y resalta la coincidencia.
    const byPath = new Map<string, SearchMatch[]>();
    for (const m of matches) {
      const list = byPath.get(m.path) ?? [];
      list.push(m);
      byPath.set(m.path, list);
    }

    const flags = cs.checked ? "g" : "gi";
    let regex: RegExp | null = null;
    try {
      regex = new RegExp(escapeRegExp(query), flags);
    } catch {
      regex = null;
    }

    results.innerHTML = "";
    for (const [path, ms] of byPath) {
      const group = document.createElement("div");
      group.className = "sr-group";
      group.textContent = path;
      results.appendChild(group);
      for (const m of ms) {
        const row = document.createElement("div");
        row.className = "sr-match";
        const txt = document.createElement("span");
        txt.className = "txt";
        txt.innerHTML = highlight(m.text, regex);
        const ln = document.createElement("span");
        ln.className = "ln";
        ln.textContent = String(m.line);
        row.appendChild(ln);
        row.appendChild(txt);
        row.addEventListener("click", () => hooks.openFile(path, m.line));
        results.appendChild(row);
      }
    }
  }

  function highlight(text: string, regex: RegExp | null): string {
    let safe = escapeHtml(text);
    if (!regex) return safe;
    safe = safe.replace(regex, (m) => `<mark>${m}</mark>`);
    return safe;
  }

  return {
    focus() {
      input.focus();
      input.select();
    },
  };
}

function escapeHtml(s: string): string {
  return s
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

function escapeRegExp(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}
