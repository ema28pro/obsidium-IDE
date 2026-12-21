// Revierte la doble codificación UTF-8 → CP1252 → UTF-8 que introdujeron los
// splices de PowerShell en comentarios en español. Reemplazo dirigido por
// secuencias conocidas (seguro en archivos con codificación mixta).
import fs from "node:fs";

const FILES = [
  "crates/vault/src/lib.rs",
  "src/editor.ts",
  "src/style.css",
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
  ["Ã\x8D", "Í"], ["Ã\x9A", "Ú"], ["Ã\x91", "Ñ"], ["Ã\x81", "Á"],
  ["â†’", "→"], ["â†„", "⇄"], ["â€¦", "…"], ["â€“", "–"], ["â€”", "—"],
  ["Â·", "·"], ["Â¿", "¿"], ["Â¡", "¡"], ["Â«", "«"], ["Â»", "»"],
  ["â€œ", "“"], ["â€\x9D", "”"], ["Âº", "º"], ["Âª", "ª"], ["Ã§", "ç"],
  // Regla general: Ã + byte 0x80–0xBF → codepoint 0xC0 + (byte & 0x3F)
  ["\\u00C3([\\u0080-\\u00BF])", null],
];

let total = 0;
for (const f of FILES) {
  if (!fs.existsSync(f)) continue;
  let text = fs.readFileSync(f, "utf8");
  const original = text;
  if (text.charCodeAt(0) === 0xfeff) text = text.slice(1); // BOM
  // Reversa general de 2 bytes UTF-8 (C2/C3 + byte): decodificando como CP1252,
  // cada byte 0x80-0x9F fue leído como su char especial; 0xA0-0xFF como identidad.
  const C1252_80_9F = [0x20AC, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, null, 0x017D, null, null, null, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, null, 0x017E, 0x0178];
  const byteOf = (ch) => {
    const c = ch.charCodeAt(0);
    if (c >= 0x80 && c <= 0x9f) return c; // controles: PS no los mapeó
    if (c >= 0xa0 && c <= 0xff) return c;
    const idx = C1252_80_9F.indexOf(c);
    return idx >= 0 ? 0x80 + idx : -1;
  };
  text = text.replace(/([\u00C2\u00C3])([\u0080-\u00BF\u20AC\u201A\u0192\u201E\u2026\u2020\u2021\u02C6\u2030\u0160\u2039\u0152\u017D\u2018\u2019\u201C\u201D\u2022\u2013\u2014\u02DC\u2122\u0161\u203A\u0153\u017E\u0178])/g, (m, lead, second) => {
    const b1 = byteOf(lead);
    const b2 = byteOf(second);
    if (b1 < 0 || b2 < 0) return m;
    if (b1 === 0xc3) return String.fromCharCode(0xc0 + (b2 & 0x3f));
    if (b1 === 0xc2) return String.fromCharCode(0x80 + (b2 & 0x3f));
    return m;
  });
  if (text !== original) {
    fs.writeFileSync(f, text, "utf8");
    const n = [...original].filter((c, i) => c !== text[i]).length;
    total++;
    console.log(`arreglado: ${f}`);
  }
}
console.log(total === 0 ? "nada que arreglar" : `${total} archivos restaurados`);
