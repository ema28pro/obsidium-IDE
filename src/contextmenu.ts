export interface MenuItem {
  label: string;
  danger?: boolean;
  run: () => void;
}

/** Menú contextual ligero estilo VSCode (clic derecho). */
export function showContextMenu(x: number, y: number, items: MenuItem[]) {
  if (items.length === 0) return;
  document.getElementById("ctx-menu")?.remove();

  const menu = document.createElement("div");
  menu.id = "ctx-menu";
  menu.innerHTML = items
    .map(
      (it, i) =>
        `<div class="ctx-item${it.danger ? " danger" : ""}" data-i="${i}">${it.label}</div>`
    )
    .join("");
  document.body.appendChild(menu);

  // Clamp para no salirse de la ventana.
  const rect = menu.getBoundingClientRect();
  menu.style.left = `${Math.min(x, window.innerWidth - rect.width - 8)}px`;
  menu.style.top = `${Math.min(y, window.innerHeight - rect.height - 8)}px`;

  const close = () => {
    menu.remove();
    document.removeEventListener("mousedown", onDoc, true);
    window.removeEventListener("keydown", onEsc, true);
  };
  const onDoc = (e: MouseEvent) => {
    if (!menu.contains(e.target as Node)) close();
  };
  const onEsc = (e: KeyboardEvent) => {
    if (e.key === "Escape") close();
  };

  menu.addEventListener("click", (e) => {
    const el = (e.target as HTMLElement).closest(".ctx-item") as HTMLElement | null;
    if (!el) return;
    close();
    items[Number(el.dataset.i)]?.run();
  });

  setTimeout(() => {
    document.addEventListener("mousedown", onDoc, true);
    window.addEventListener("keydown", onEsc, true);
  }, 0);
}
