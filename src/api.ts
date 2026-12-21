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
  /** Historial de carpetas recientes (pestaña Bienvenido). */
  recent?: string[];
  /** Estado de sesión estilo VSCode (tabs, split, modos, árbol…). */
  session?: Record<string, unknown> | null;
}

// ---------------------------------------------------------------------------
// Control de código (git.rs) y extensiones (openvsx.rs)
// ---------------------------------------------------------------------------

export interface GitChange {
  path: string;
  /** M | A | D | R | ? (U para conflictos sin resolver) */
  status: string;
  staged: boolean;
}

export interface OpenVsxInstallResult {
  installed: boolean;
  id: string;
  path: string;
  name: string;
  version: string;
  displayName?: string | null;
  description?: string | null;
  publisher?: string | null;
  openvsxVersion?: string | null;
}

// ---------------------------------------------------------------------------
// LSP (puente a lsp-core en Rust)
// ---------------------------------------------------------------------------

export interface LspDiagnostic {
  range: {
    start: { line: number; character: number };
    end: { line: number; character: number };
  };
  message: string;
  severity?: number;
  source?: string;
  code?: number | string;
}

export interface LspCompletionItem {
  label: string | { value: string };
  insertText?: string;
  detail?: string;
  documentation?: string | { value: string };
  kind?: number;
  sortText?: string;
  filterText?: string;
}

export interface LspServerStatus {
  id: string;
  languages: string[];
  installed: boolean;
  running: boolean;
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
  search: (query: string, caseSensitive: boolean, max: number) =>
    invoke<SearchMatch[]>("search_vault", { query, caseSensitive, max }),
  lspDidOpen: (path: string, language: string, content: string) =>
    invoke<void>("lsp_did_open", { path, language, content }).catch(() => {}),
  lspDidChange: (path: string, language: string, content: string) =>
    invoke<void>("lsp_did_change", { path, language, content }).catch(() => {}),
  lspDidSave: (path: string, language: string) =>
    invoke<void>("lsp_did_save", { path, language }).catch(() => {}),
  lspDidClose: (path: string, language: string) =>
    invoke<void>("lsp_did_close", { path, language }).catch(() => {}),
  lspCompletion: (path: string, language: string, line: number, character: number) =>
    invoke<LspCompletionItem[]>("lsp_completion", { path, language, line, character }).catch(
      () => []
    ),
  lspHover: (path: string, language: string, line: number, character: number) =>
    invoke<string | null>("lsp_hover", { path, language, line, character }).catch(() => null),
  lspDiagnostics: (path: string) =>
    invoke<LspDiagnostic[]>("lsp_diagnostics", { path }).catch(() => []),
  lspStatus: () => invoke<LspServerStatus[]>("lsp_status"),
  extRealStatus: () =>
    invoke<{ running: boolean; extensions: string[]; entry: string }>("exthost_real_status").catch(
      () => null
    ),
  extRealStart: (vaultRoot: string) =>
    invoke<{ running: boolean }>("exthost_real_start", { vaultRoot }).catch(() => null),
  extRealResolve: (kind: string, id: string, picked?: number, value?: string) =>
    invoke<boolean>("exthost_real_resolve", { kind, id, picked: picked ?? null, value: value ?? null }).catch(
      () => false
    ),
  pickFile: () => invoke<string | null>("pick_file"),
  extStatus: () =>
    invoke<{ runtime: string; runtimeAvailable: boolean; running: boolean; extensions: string[] }>(
      "ext_status"
    ),
  extInstall: (vsixPath: string) => invoke<Record<string, unknown>>("ext_install", { vsixPath }),
  extLoad: (extensionPath: string) =>
    invoke<{
      name: string;
      id: string;
      version: string;
      activated: boolean;
      commands: string[];
      compatibility?: { supported: string[]; unsupported: string[] };
    }>("ext_load", { extensionPath }).catch((e) => {
      alert(`No se pudo activar la extensión: ${e}`);
      return null;
    }),
  extCommand: (name: string, args?: unknown[]) =>
    invoke<unknown>("ext_command", { name, args: args ?? null }),
  extOpen: (path: string, text: string) =>
    invoke<void>("ext_open", { path, text }).catch(() => {}),
  extChange: (path: string, text: string) =>
    invoke<void>("ext_change", { path, text }).catch(() => {}),
  extProvide: (path: string, language: string, line: number, character: number) =>
    invoke<LspCompletionItem[]>("ext_provide", { path, language, line, character }).catch(() => []),
  extRequest: (method: string, params?: Record<string, unknown>) =>
    invoke<unknown>("ext_request", { method, params: params ?? null }).catch(() => null),
  extSetCwd: (cwd: string) => invoke<void>("ext_set_cwd", { cwd }).catch(() => {}),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  gitStatus: (vaultRoot: string) => invoke<GitChange[]>("git_status", { vaultRoot }),
  gitStage: (vaultRoot: string, paths: string[]) => invoke<void>("git_stage", { vaultRoot, paths }),
  gitUnstage: (vaultRoot: string, paths: string[]) => invoke<void>("git_unstage", { vaultRoot, paths }),
  gitCommit: (vaultRoot: string, message: string) =>
    invoke<{ ok: boolean; output: string }>("git_commit", { vaultRoot, message }),
  gitDiff: (vaultRoot: string, path: string, staged: boolean) =>
    invoke<string>("git_diff", { vaultRoot, path, staged }),
  gitShowHead: (vaultRoot: string, path: string) => invoke<string>("git_show_head", { vaultRoot, path }),
  extInstallFromOpenvsx: (id: string) =>
    invoke<OpenVsxInstallResult>("ext_install_from_openvsx", { id }),
  extExtensionsDir: () => invoke<string>("ext_extensions_dir"),
};
