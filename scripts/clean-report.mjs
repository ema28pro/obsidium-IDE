// Filtra falsos positivos del scan (window.* del DOM en bundles de webviews,
// arrays minificados) y genera el informe limpio de APIs faltantes.
import fs from "node:fs";

const data = JSON.parse(fs.readFileSync("out/reports/api-usage.json", "utf8"));

const DOM = new Set([
  "addEventListener", "removeEventListener", "location", "document", "console",
  "getComputedStyle", "setTimeout", "clearTimeout", "setInterval", "clearInterval",
  "process", "requestAnimationFrame", "cancelAnimationFrame", "innerWidth",
  "innerHeight", "getSelection", "crypto", "devicePixelRatio", "navigator",
  "visualViewport", "matchMedia", "scrollX", "scrollY", "open", "dispatchEvent",
  "localStorage", "URL", "Buffer", "parseInt", "prompt", "parent", "close",
  "focus", "blur", "alert", "confirm", "postMessage", "HTMLIFrameElement", "HTMLElement",
]);

const clean = data.ranking.filter((r) => {
  const [ns, prop] = r.api.split(".");
  if (ns === "window" && DOM.has(prop)) return false;
  if (ns === "debug" || ns === "comments") return false;
  if (ns === "commands" && (prop === "js" || prop === "push")) return false;
  if (ns === "env" && prop === "stack") return false;
  return true;
});

const missing = clean
  .filter((r) => r.implementada === "❌" && r.extensiones >= 2)
  .slice(0, 50);

const rows = missing.map(
  (r) => `| vscode.${r.api} | ${r.extensiones} | ${r.usos} |`
);
const out = [
  "# APIs de vscode.* faltantes (informe limpio, sin ruido DOM)",
  "",
  `Escaneadas: ${data.escaneadas} .vsix · APIs distintas detectadas: ${data.totalApisDistintas}`,
  "Prioridad = nº de extensiones distintas que usan la API.",
  "",
  "| API | Extensiones | Usos |",
  "|---|---|---|",
  ...rows,
].join("\n");
fs.writeFileSync("out/reports/MISSING-APIS-CLEAN.md", out);
console.log(missing.slice(0, 35).map((r) => `${r.api} (${r.extensiones} exts)`).join("\n"));
