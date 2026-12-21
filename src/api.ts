import { invoke, convertFileSrc } from "@tauri-apps/api/core";

// Tipos espejo de los structs Rust (serde con rename_all = "camelCase").

export interface Heading {
  level: number;
  text: string;
  line: number;
}

export interface FileInfo {
  path: string;
  name: string;
  stem: string;
  isMd: boolean;
  headings: Heading[];
}

export interface LinkEntry {
  from: string;
  target: string;
  resolved: string | null;
  anchor: string | null;
  kind: string;
}

export interface BacklinkEntry {
  source: string;
  context: string;
}

export interface GraphNode {
  id: string;
  label: string;
  degree: number;
}

export interface GraphEdge {
  source: string;
  target: string;
}

export interface VaultIndex {
  files: FileInfo[];
  links: LinkEntry[];
  backlinks: Record<string, BacklinkEntry[]>;
  graph: { nodes: GraphNode[]; edges: GraphEdge[] };
}

export interface OpenVaultResult {
  root: string;
  index: VaultIndex;
}

export interface SearchMatch {
  path: string;
  line: number;
  text: string;
}

export interface Settings {
  lastVault: string | null;
  notesVault: string | null;
}

export const api = {
  pickVault: () => invoke<string | null>("pick_vault"),
  openVault: (path: string) => invoke<OpenVaultResult>("open_vault", { path }),
  index: () => invoke<VaultIndex>("get_index"),
  readFile: (path: string) => invoke<string>("read_file", { path }),
  saveFile: (path: string, content: string) => invoke<void>("save_file", { path, content }),
  createFile: (path: string, content = "") => invoke<void>("create_file", { path, content }),
  deleteFile: (path: string) => invoke<void>("delete_file", { path }),
  renameFile: (from: string, to: string) => invoke<void>("rename_file", { from, to }),
  renderMarkdown: (path: string) => invoke<string>("render_markdown", { path }),
  resolveLink: (target: string, from?: string) =>
    invoke<string | null>("resolve_link", { target, from: from ?? null }),
  search: (query: string, caseSensitive: boolean, max: number) =>
    invoke<SearchMatch[]>("search_vault", { query, caseSensitive, max }),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
};
