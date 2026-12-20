import { state } from "./state";

export interface QuickOpenHooks {
  openFile: (path: string) => void;
}

/** Apertura rápida estilo VSCode: Ctrl+P + filtro por ruta. */
export function initQuickOpen(hooks: QuickOpenHooks) {
  let overlay: HTMLDivElement | null = null;

  window.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "p") return;
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "p") {
      e.preventDefault();
      if (overlay) hide();
      else show();
    }
  });

  function show() {
    if (!state.index) return;
    overlay = document.createElement("div");
    overlay.id = "quickopen";
    overlay.innerHTML = `<div class="qo-box"><input placeholder="Abrir nota… (escribe para filtrar)" spellcheck="false" /><div class="qo-list"></div></div>`;
    document.body.appendChild(overlay);
    overlay.addEventListener("mousedown", (e) => {
      if (e.target === overlay) hide();
    });

    const input = overlay.querySelector("input")!;
    const list = overlay.querySelector(".qo-list")!;
    let selected = 0;

    const files = () => state.index!.files;

    const refresh = () => {
      const q = input.value.trim().toLowerCase();
      const items = files()
        .filter((f) => !q || f.path.toLowerCase().includes(q))
        .slice(0, 40);
      selected = 0;
      list.innerHTML =
        items.length === 0
          ? '<div class="qo-empty">Sin resultados</div>'
          : items
              .map(
                (f, i) =>
                  `<div class="qo-item ${i === 0 ? "sel" : ""}" data-path="${f.path}">
                    <span>${f.name}</span><span class="qo-path">${f.path}</span>
                  </div>`
              )
              .join("");
    };

    const move = (dir: number) => {
      const items = [...overlay!.querySelectorAll<HTMLElement>(".qo-item")];
      if (items.length === 0) return;
      selected = (selected + dir + items.length) % items.length;
      items.forEach((el, i) => el.classList.toggle("sel", i === selected));
      items[selected].scrollIntoView({ block: "nearest" });
    };

    const pick = (path?: string) => {
      if (path) hooks.openFile(path);
      hide();
    };

    input.addEventListener("input", refresh);
    input.addEventListener("keydown", (e) => {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        move(1);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        move(-1);
      } else if (e.key === "Enter") {
        const items = [...overlay!.querySelectorAll<HTMLElement>(".qo-item")];
        pick(items[selected]?.dataset.path);
      } else if (e.key === "Escape") {
        hide();
      }
    });
    list.addEventListener("click", (e) => {
      const item = (e.target as HTMLElement).closest(".qo-item") as HTMLElement | null;
      pick(item?.dataset.path);
    });

    input.focus();
    refresh();
  }

  function hide() {
    overlay?.remove();
    overlay = null;
  }
}
