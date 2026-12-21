// Revierte la doble codificación UTF-8 → CP1252 → UTF-8 que introdujeron los
// splices de PowerShell en comentarios en español. Reemplazo dirigido por
// secuencias conocidas (seguro en archivos con codificación mixta).
import fs from "node:fs";

const FILES = [
  "crates/vault/src/lib.rs",
  "src/editor.ts",
  "src-tauri/src/commands.rs",
  "src-tauri/src/lsp.rs",
  "src-tauri/src/ext_host.rs",
  "src-tauri/src/lib.rs",
  "src-tauri/src/state.rs",
  "src-tauri/src/terminal.rs",
  "src/markdownmodes.ts",
  "src/bottompanel.ts",
];

// Secuencias de mojibake → carácter correcto (CP1252 del byte UTF-8).
const MAP = [
  ["Ã­", "í"], ["Ã¡", "á"], ["Ã©", "é"], ["Ã³", "ó"], ["Ãº", "ú"],
  ["Ã±", "ñ"], ["Ã¼", "ü"], ["Ã‰", "É"], ["Ã‘", "Ñ"], ["Ã\xAD", "í"],
  ["â†’", "→"], ["â†„", "⇄"], ["â€¦", "…"], ["â€“", "–"], ["â€”", "—"],
  ["Â·", "·"], ["Â¿", "¿"], ["Â¡", "¡"], ["Â«", "«"], ["Â»", "»"],
  ["â€œ", "“"], ["â€\x9D", "”"], ["Âº", "º"], ["Âª", "ª"], ["Ã§", "ç"],
];

let total = 0;
for (const f of FILES) {
  if (!fs.existsSync(f)) continue;
  let text = fs.readFileSync(f, "utf8");
  const original = text;
  if (text.charCodeAt(0) === 0xfeff) text = text.slice(1); // BOM
  for (const [bad, good] of MAP) text = text.split(bad).join(good);
  if (text !== original) {
    fs.writeFileSync(f, text, "utf8");
    const n = [...original].filter((c, i) => c !== text[i]).length;
    total++;
    console.log(`arreglado: ${f}`);
  }
}
console.log(total === 0 ? "nada que arreglar" : `${total} archivos restaurados`);
