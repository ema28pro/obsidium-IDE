import type { FileInfo, VaultIndex } from "./api";
import { api } from "./api";

/** Estado global simple de la app. */
export const state = {
  root: null as string | null,
  index: null as VaultIndex | null,
};

export function setIndex(index: VaultIndex) {
  state.index = index;
}

export function findFile(path: string): FileInfo | null {
  return state.index?.files.find((f) => f.path === path) ?? null;
}

export function basename(p: string): string {
  const i = Math.max(p.lastIndexOf("/"), p.lastIndexOf("\\"));
  return i >= 0 ? p.slice(i + 1) : p;
}

/**
 * Resuelve un nombre de nota (estilo Obsidian) a una ruta del vault:
 * por nombre exacto de nota, por ruta o por sufijo de ruta.
 */
export function resolveWikiName(target: string): string | null {
  const index = state.index;
  if (!index) return null;
  const t = target
    .trim()
    .replace(/\\/g, "/")
    .replace(/\.md$/i, "")
    .replace(/^\.?\//, "")
    .toLowerCase();
  if (!t) return null;

  const files = index.files.filter((f) => f.isMd);
  let hit =
    files.find((f) => f.stem.toLowerCase() === t) ??
    files.find((f) => f.path.toLowerCase() === t);
  if (!hit) {
    hit = files.find((f) => f.path.toLowerCase().endsWith("/" + t));
  }
  return hit ? hit.path : null;
}

/**
 * Abre por nombre de enlace: resuelve y, si no existe y el backend lo marcó
 * como faltante, ofrece crear la nota (comportamiento Obsidian).
 */
export async function openByLink(
  target: string,
  missing: boolean,
  isMdLink: boolean,
  from: string | null,
  openFile: (path: string, line?: number) => void
): Promise<void> {
  const t = target.trim();
  if (!t) return;

  // 1) ¿El backend ya resolvió a una ruta existente?
  let path =
    state.index?.files.find((f) => f.path.toLowerCase() === t.toLowerCase().replace(/\\/g, "/"))
      ?.path ?? null;

  // 2) Resolver como nombre de nota
  if (!path && !isMdLink) path = resolveWikiName(t);

  // 3) Pedir resolución al backend (enlaces .md relativos, etc.)
  if (!path) {
    try {
      const resolved = await api.resolveLink(t, from ?? undefined);
      if (resolved) path = resolved;
    } catch {
      /* sin vault o error: seguimos con la creación */
    }
  }

  if (path) {
    openFile(path);
    return;
  }

  if (missing) {
    const name = t.replace(/\\/g, "/").split("/").pop() ?? t;
    if (!confirm(`"${name}" no existe todavía. ¿Crear la nota?`)) return;
    const newPath = t.endsWith(".md") ? t : `${t}.md`;
    try {
      await api.createFile(newPath, `# ${newPath.replace(/\.md$/, "").split("/").pop()}\n\n`);
      const index = await api.index();
      setIndex(index);
      openFile(newPath);
    } catch (e) {
      alert(`No se pudo crear la nota: ${e}`);
    }
  } else {
    alert(`No se encontró la nota "${name}".`);
  }
}
