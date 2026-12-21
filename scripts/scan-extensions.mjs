// ---------------------------------------------------------------------------
// Scanner de extensiones de VSCode / Open VSX
// ---------------------------------------------------------------------------
// Fase A: top N extensiones por descargas (Open VSX) → metadatos + package.json
//         → frecuencia de `contributes` (qué superficies declaran).
// Fase B: para el top M, descarga el .vsix (cap de tamaño), extrae los .js con
//         un parser zip mínimo y cuenta el uso real de APIs `vscode.*`.
// Salida: out/reports/*.json + MISSING-APIS.md con la lista priorizada de
//         APIs que Obsidium aún no implementa.
//
// Uso: node scripts/scan-extensions.mjs [total=1000] [scanTop=100]
// ---------------------------------------------------------------------------

import fs from "node:fs";
import path from "node:path";
import { inflateRawSync } from "node:zlib";
import { fileURLToPath } from "node:url";

const SEARCH = "https://open-vsx.org/api/-/search";
const TOTAL = Number(process.argv[2] ?? 1000);
const SCAN_TOP = Number(process.argv[3] ?? 100);
const MAX_VSIX_BYTES = 25 * 1024 * 1024;
const PAGE = 50;

const outDir = path.join(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
  "out",
  "reports"
);
fs.mkdirSync(outDir, { recursive: true });

const writeJson = (name, data) =>
  fs.writeFileSync(path.join(outDir, name), JSON.stringify(data, null, 2));

// --- Utilidades -------------------------------------------------------------

async function getJson(url, tries = 2) {
  for (let i = 0; i < tries; i++) {
    try {
      const res = await fetch(url, {
        headers: { accept: "application/json" },
        signal: AbortSignal.timeout(20_000),
      });
      if (res.ok) return await res.json();
      if (res.status === 404) return null;
      throw new Error(`${res.status}`);
    } catch (e) {
      if (i === tries - 1) throw e;
      await new Promise((r) => setTimeout(r, 400));
    }
  }
}

async function pool(items, worker, concurrency = 12) {
  const results = new Array(items.length);
  let next = 0;
  await Promise.all(
    Array.from({ length: Math.min(concurrency, items.length) }, async () => {
      while (next < items.length) {
        const i = next++;
        try {
          results[i] = await worker(items[i], i);
        } catch (e) {
          results[i] = { error: String(e?.message ?? e) };
        }
      }
    })
  );
  return results;
}

// --- Parser zip mínimo (sin dependencias) -----------------------------------

function* zipEntries(buf) {
  let eocd = -1;
  for (let i = buf.length - 22; i >= Math.max(0, buf.length - 65558); i--) {
    if (buf[i] === 0x50 && buf[i + 1] === 0x4b && buf[i + 2] === 0x05 && buf[i + 3] === 0x06) {
      eocd = i;
      break;
    }
  }
  if (eocd < 0) return;
  const count = buf.readUInt16LE(eocd + 10);
  let off = buf.readUInt32LE(eocd + 16);
  for (let n = 0; n < count; n++) {
    if (off + 46 > buf.length || buf.readUInt32LE(off) !== 0x02014b50) return;
    const method = buf.readUInt16LE(off + 10);
    const compSize = buf.readUInt32LE(off + 20);
    const nameLen = buf.readUInt16LE(off + 28);
    const extraLen = buf.readUInt16LE(off + 30);
    const commentLen = buf.readUInt16LE(off + 32);
    const localOff = buf.readUInt32LE(off + 42);
    const name = buf.slice(off + 46, off + 46 + nameLen).toString("utf8");
    off += 46 + nameLen + extraLen + commentLen;
    if (!name.endsWith(".js") && !name.endsWith(".cjs") && !name.endsWith(".mjs")) continue;
    if (compSize === 0 || localOff + 30 > buf.length) continue;
    const nameLenL = buf.readUInt16LE(localOff + 26);
    const extraLenL = buf.readUInt16LE(localOff + 28);
    const dataStart = localOff + 30 + nameLenL + extraLenL;
    const data = buf.slice(dataStart, dataStart + compSize);
    try {
      yield { name, content: method === 0 ? data : inflateRawSync(data) };
    } catch {
      /* entrada corrupta: se salta */
    }
  }
}

// --- Escaneo de uso de APIs vscode.* ----------------------------------------

const NAMESPACES = [
  "window", "workspace", "commands", "languages", "env", "extensions", "debug",
  "tasks", "scm", "authentication", "notebooks", "comments", "l10n", "chat",
  "Uri", "Range", "Position", "Selection", "Diagnostic", "DiagnosticSeverity",
  "DiagnosticCollection", "EventEmitter", "Disposable", "MarkdownString",
  "TextEdit", "WorkspaceEdit", "ThemeIcon", "ThemeColor", "CancellationTokenSource",
  "CodeAction", "CodeActionKind", "CodeLens", "CompletionItem", "CompletionItemKind",
  "CompletionList", "Hover", "Location", "SymbolKind", "SymbolInformation",
  "StatusBarAlignment", "ViewColumn", "SnippetString", "TreeItem", "QuickPickItem",
  "InputBoxOptions", "OutputChannel", "TextDocument", "TextEditor", "TextEditorEdit",
  "ConfigurationTarget", "ProgressLocation", " FileType", "RelativePattern",
  "DocumentLink", "CallHierarchyItem", "TypeHierarchyItem", "InlayHint", "LogLevel",
];

const nsAlt = NAMESPACES.map((n) => n.replace(/\s/g, "")).join("|");
const reDestructure =
  /(?:const|let|var)\s*\{([^}]+)\}\s*=\s*(?:require\s*\(\s*["']vscode["']\s*\)|await\s+import\s*\(["']vscode["']\s*\))/g;
const reUsage = new RegExp(
  `(?:\\bvscode\\s*\\.\\s*)?\\b(${nsAlt})\\s*\\.\\s*([A-Za-z_]\\w*)`,
  "g"
);

function extractApiUsage(js) {
  const counts = new Map();
  const bump = (key) => counts.set(key, (counts.get(key) ?? 0) + 1);

  // Nombres destructurados de `const { window, commands } = require("vscode")`
  const extra = new Set();
  for (const m of js.matchAll(reDestructure)) {
    for (const part of m[1].split(",")) {
      const name = part.trim().split(":").pop().trim();
      if (NAMESPACES.includes(name)) extra.add(name);
    }
  }

  for (const m of js.matchAll(reUsage)) {
    // evita falsos positivos tipo "this.window." / "obj.commands."
    const before = js.slice(Math.max(0, m.index - 12), m.index);
    if (/[\w.\)\]]$/.test(before) && !/vscode\s*\.\s*$/.test(before)) continue;
    bump(`${m[1]}.${m[2]}`);
  }
  return counts;
}

// --- Nuestro estado de implementación (para el informe MISSING) --------------

const IMPLEMENTED = new Set([
  "commands.registerCommand", "commands.executeCommand", "commands.registerTextEditorCommand",
  "languages.registerCompletionItemProvider", "languages.registerDocumentFormattingEditProvider",
  "languages.registerDocumentRangeFormattingEditProvider", "languages.createDiagnosticCollection",
  "languages.setTextEditorDecoration", 
  "window.showInformationMessage", "window.showWarningMessage", "window.showErrorMessage",
  "window.showQuickPick", "window.showInputBox", "window.createOutputChannel",
  "window.activeTextEditor", "window.onDidChangeActiveTextEditor",
  "workspace.workspaceFolders", "workspace.getConfiguration", "workspace.name",
  "extensions.getExtension",
  "Uri.file", "Uri.parse", "Range", "Position", "Selection", "Diagnostic",
  "DiagnosticSeverity", "EventEmitter", "Disposable", "MarkdownString", "TextEdit",
]);

// --- MAIN --------------------------------------------------------------------

console.log(`[1/4] Buscando ${TOTAL} extensiones en Open VSX (por descargas)…`);
const metas = [];
for (let offset = 0; offset < TOTAL; offset += PAGE) {
  const data = await getJson(`${SEARCH}?size=${PAGE}&offset=${offset}&sortBy=downloadCount&sortOrder=desc`);
  const batch = data?.extensions ?? [];
  if (batch.length === 0) break;
  for (const e of batch) {
    metas.push({
      namespace: e.namespace,
      name: e.name,
      displayName: e.displayName,
      version: e.version,
      downloads: e.downloadCount ?? 0,
      manifestUrl: e.files?.manifest ?? null,
      downloadUrl: e.files?.download ?? null,
    });
  }
  process.stdout.write(`  página ${Math.floor(offset / PAGE) + 1}: ${metas.length} acumuladas\r`);
}
console.log(`\n  → ${metas.length} extensiones encontradas`);
writeJson("extensions-meta.json", metas);

console.log("[2/4] Descargando manifiestos (package.json) de cada extensión…");
const MANIFEST_CONCURRENCY = 14;
// El item de búsqueda no trae files.manifest: pedimos el endpoint de versión,
// que incluye manifest + download (y puede ofrecer builds por plataforma).
const manifests = await pool(metas, async (m) => {
  const ext = await getJson(`https://open-vsx.org/api/${m.namespace}/${m.name}/${m.version}`);
  const f = ext?.files ?? {};
  const manifest = f.manifest ? await getJson(f.manifest) : null;
  return { ...m, downloadUrl: m.downloadUrl ?? f.download ?? null, manifest };
});
const valid = manifests.filter(Boolean);
console.log(`  → ${valid.length} extensiones procesadas (${valid.filter((v) => v.manifest).length} con manifiesto)`);

// Frecuencia de contributes (declarativo)
const contribCount = new Map();
const activationCount = new Map();
for (const v of valid) {
  const contribs = v.manifest?.contributes ?? {};
  if (!v.manifest) continue;
  for (const key of Object.keys(contribs)) {
    contribCount.set(key, (contribCount.get(key) ?? 0) + 1);
  }
  for (const ev of v.manifest?.activationEvents ?? []) {
    const norm = ev.replace(/^(onCommand:|onLanguage:|onStartupFinished).*/, (s, p) =>
      p === "onStartupFinished" ? "onStartupFinished" : s.split(":")[0] + ":*"
    );
    activationCount.set(norm, (activationCount.get(norm) ?? 0) + 1);
  }
}
writeJson("contributes-count.json", {
  total: valid.length,
  contributes: [...contribCount.entries()].sort((a, b) => b[1] - a[1]),
  activationEvents: [...activationCount.entries()].sort((a, b) => b[1] - a[1]),
});

console.log(`[3/4] Descargando .vsix del top ${SCAN_TOP} y escaneando uso real de APIs…`);
const scannable = valid
  .slice()
  .sort((a, b) => b.downloads - a.downloads)
  .filter((v) => v.downloadUrl)
  .slice(0, SCAN_TOP);

const apiCounts = new Map();
const apiExtensions = new Map(); // api -> set de ids de extensiones que la usan
let scanned = 0;
let skipped = 0;

await pool(scannable, async (v) => {
  const head = await fetch(v.downloadUrl, { method: "HEAD" });
  const size = Number(head.headers.get("content-length") ?? 0);
  if (size > MAX_VSIX_BYTES) {
    skipped++;
    return null;
  }
  const res = await fetch(v.downloadUrl, { signal: AbortSignal.timeout(60_000) });
  if (!res.ok) throw new Error(`vsix ${res.status}`);
  const buf = Buffer.from(await res.arrayBuffer());
  for (const entry of zipEntries(buf)) {
    const js = entry.content.toString("utf8");
    for (const [api, count] of extractApiUsage(js)) {
      apiCounts.set(api, (apiCounts.get(api) ?? 0) + count);
      if (!apiExtensions.has(api)) apiExtensions.set(api, new Set());
      apiExtensions.get(api).add(`${v.namespace}.${v.name}`);
    }
  }
  scanned++;
  process.stdout.write(`  escaneadas ${scanned}/${scannable.length} (omitidas ${skipped})\r`);
  return null;
}, 6);
console.log(`\n  → ${scanned} .vsix escaneados, ${skipped} omitidos por tamaño`);

console.log("[4/4] Generando informe de APIs faltantes…");
const ranked = [...apiCounts.entries()]
  .sort((a, b) => b[1] - a[1])
  .map(([api, count]) => ({
    api,
    usos: count,
    extensiones: apiExtensions.get(api)?.size ?? 0,
    implementada: IMPLEMENTED.has(api) ? "✅" : "❌",
  }));

writeJson("api-usage.json", {
  escaneadas: scanned,
  totalApisDistintas: ranked.length,
  ranking: ranked,
});

// Informe legible: prioridad = nº de extensiones que la usan
const missing = ranked.filter((r) => r.implementada === "❌" && r.extensiones >= 2);
const lines = [
  "# APIs de vscode.* faltantes en Obsidium",
  "",
  `Basado en ${scanned} extensiones (top por descargas de Open VSX, ${valid.length} metadatos).`,
  `Prioridad = nº de extensiones distintas que usan la API.`,
  "",
  "| API | Extensiones que la usan | Usos | Estado |",
  "|---|---|---|---|",
  ...missing
    .slice(0, 60)
    .map((r) => `| vscode.${r.api} | ${r.extensiones} | ${r.usos} | ❌ |`),
  "",
  "## Ya implementadas (más usadas)",
  "",
  ...ranked
    .filter((r) => r.implementada === "✅")
    .slice(0, 30)
    .map((r) => `- vscode.${r.api} — ${r.extensiones} extensiones`),
];
fs.writeFileSync(path.join(outDir, "MISSING-APIS.md"), lines.join("\n"));

console.log(`\n✅ Informes en out/reports/ — APIs distintas: ${ranked.length}, faltantes relevantes: ${missing.length}`);
