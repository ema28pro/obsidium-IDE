// INTEGRACIÓN: llamar initGrammarBridge() desde main.ts
//
// ---------------------------------------------------------------------------
// Puente TextMate → Monaco para las extensiones (fase 2b)
// ---------------------------------------------------------------------------
//
// Las extensiones declaran `contributes.grammars` (gramáticas TextMate) y
// `contributes.languages` (aliases). El extension host (src-tauri/ext-host/
// host.mjs) lee los archivos y los notifica; Rust los re-emitte como eventos
// Tauri:
//
//   "ext-grammar"          { language, scopeName, content }   (JSON como string)
//   "ext-grammar-language" { id, aliases?, extensions? }
//   "ext-theme"            { name, colors, tokenColors? }
//
// Este módulo conecta esas gramáticas con Monaco usando:
//   - onigasm (WASM de Oniguruma) como motor de regex,
//   - monaco-textmate (Registry de vscode-textmate sobre onigasm).
//
// DECISIÓN DE IMPLEMENTACIÓN (documentada): `monaco-textmate` NO trae el
// helper de conexión con Monaco (ese vive en `monaco-editor-textmate`, un
// paquete aparte). Lo implementamos a mano con
// `monaco.languages.setTokensProvider(languageId, EncodedTokensProvider)`.
//
// Detalle importante del formato binario: el layout de metadatos de
// monaco-textmate (herencia vscode-textmate) NO coincide con el de Monaco
// moderno, así que `tokenizeEncoded` re-compacta los bits de cada token:
//
//   TextMate (monaco-textmate): lang 0-7 | tokenType 8-10 | fontStyle 11-13
//                               | foreground 14-22 | background 23-31
//   Monaco (encodedTokenAttributes.js):
//                               lang 0-7 | tokenType 8-9 | balancedBrackets 10
//                               | fontStyle 11-14 | foreground 15-23
//                               | background 24-31 (¡8 bits!)
//
// Colores: los ids de color de TextMate apuntan al color map del Registry,
// que es distinto del mapa de colores del tema de Monaco. Para no pisar los
// colores de los idiomas Monarch (rust, markdown…), `setColorMap` recibe un
// mapa MERGEADO: [0..base) = colores del tema de Monaco (snapshot leído del
// registro interno de tokenización) y [base..) = colores TextMate, con un
// `monacoColorBase` que desplaza los ids de foreground en el remap. El campo
// background de Monaco solo tiene 8 bits, así que los ids de fondo NO se
// desplazan (los backgrounds de tokens TextMate son raros; con id 0 Monaco
// usa el fondo por defecto).
//
// Tema: si un tema de extensión trae `tokenColors` (reglas TextMate), se
// aplica al Registry (`registry.setTheme`) y se re-tokeniza; si no, los tokens
// salen en el color por defecto (los colores del tema de Monaco no se pueden
// resolver por scope en tokens encoded).
//
// Limitaciones conocidas (MVP):
//   - Gramáticas .tmLanguage (XML plist) se ignoran en el host (solo JSON).
//   - `monaco-textmate` 3.0.1 cachea la Grammar la primera vez que la crea con
//     languageId 0 (bug conocido); aquí es irrelevante porque el remap fija
//     los bits de languageId al encoded id de Monaco del idioma conectado.
//   - Los embeddedLanguages de gramáticas compuestas (HTML→JS…) se resuelven
//     con las gramáticas conocidas al conectar; cambiar el tema de Monaco
//     después de este snapshot puede desalinear colores mergeados.

import * as monaco from "monaco-editor";
import { INITIAL, Registry } from "monaco-textmate";
import type { IGrammarDefinition, StackElement } from "monaco-textmate";
import { loadWASM } from "onigasm";
import { listen } from "@tauri-apps/api/event";

// ---------------------------------------------------------------------------
// Estado
// ---------------------------------------------------------------------------

interface ExtGrammarPayload {
  language: string | null;
  scopeName: string;
  content: string;
}

interface ExtGrammarLanguagePayload {
  id: string;
  aliases?: string[];
  extensions?: string[];
}

interface ExtThemePayload {
  name: string;
  colors: Record<string, string>;
  tokenColors?: Array<{
    token?: string;
    scope?: string | string[];
    foreground?: string;
    background?: string;
    fontStyle?: string;
  }>;
}

/** scopeName → { language (puede ser null para scopes solo-embebibles), content } */
const grammarByScope = new Map<string, { language: string | null; content: string }>();
/** language id → aliases/extensions declarados por la extensión */
const languageMeta = new Map<string, ExtGrammarLanguagePayload>();

let registry: Registry | null = null;
let initPromise: Promise<void> | null = null;
let initDone = false;

// Registro interno de tokenización de Monaco: la única forma (estable en la
// práctica, aunque ruta interna) de leer el color map del tema activo sin
// pisarlo. Si la importación falla, seguimos sin override de colores.
let internalTokenizationRegistry: { getColorMap(): unknown[] | null } | null = null;

/** colorMap base de Monaco (índice i = colorId i); null hasta el snapshot. */
let monacoBaseColors: (string | null)[] | null = null;
/** Desplazamiento de los ids de color TextMate dentro del mapa mergeado. */
let monacoColorBase = 256;
/** ¿Ya aplicamos un override con setColorMap? (impide re-snapshot limpio) */
let colorMapApplied = false;

// ---------------------------------------------------------------------------
// Eventos del extension host
// ---------------------------------------------------------------------------

function onGrammar(payload: ExtGrammarPayload): void {
  if (!payload?.scopeName || typeof payload.content !== "string") return;
  grammarByScope.set(payload.scopeName, {
    language: typeof payload.language === "string" && payload.language ? payload.language : null,
    content: payload.content,
  });
  scheduleWireAll();
}

function onGrammarLanguage(payload: ExtGrammarLanguagePayload): void {
  if (!payload?.id) return;
  languageMeta.set(payload.id, payload);
  // Registrar el idioma ya (con aliases) si nadie lo registró todavía: así
  // cuando llegue la gramática los aliases ya están en Monaco.
  registerLanguageIfNeeded(payload.id);
}

/** Idiomas declarados por contribuciones de extensiones ya registrados. */
const registeredByUs = new Set<string>();

function registerLanguageIfNeeded(id: string): void {
  if (monaco.languages.getLanguages().some((l) => l.id === id)) return;
  const meta = languageMeta.get(id);
  monaco.languages.register({
    id,
    aliases: meta?.aliases,
    extensions: meta?.extensions,
  });
  registeredByUs.add(id);
}

// ---------------------------------------------------------------------------
// Registro de monaco-textmate
// ---------------------------------------------------------------------------

function createRegistry(): Registry {
  return new Registry({
    getGrammarDefinition: async (scopeName: string): Promise<IGrammarDefinition> => {
      const entry = grammarByScope.get(scopeName);
      if (entry) return { format: "json", content: entry.content };
      // Scope desconocido (dependencia include de otra gramática que no
      // tenemos): gramática vacía para que el Registry no falle en seco.
      return { format: "json", content: JSON.stringify({ scopeName, patterns: [] }) };
    },
  });
}

// ---------------------------------------------------------------------------
// Conexión con Monaco
// ---------------------------------------------------------------------------

let wireQueued = false;

function scheduleWireAll(): void {
  if (!initDone || wireQueued) return;
  wireQueued = true;
  queueMicrotask(() => {
    wireQueued = false;
    void wireAll();
  });
}

async function wireAll(): Promise<void> {
  if (!registry || !initDone) return;
  updateColorMap();
  for (const [scopeName, entry] of grammarByScope) {
    if (!entry.language) continue;
    await wireLanguage(entry.language, scopeName);
  }
}

async function wireLanguage(languageId: string, scopeName: string): Promise<void> {
  if (!registry) return;
  try {
    registerLanguageIfNeeded(languageId);
    const encodedId = monaco.languages.getEncodedLanguageId(languageId);
    // Embedded languages: mapear cada scope conocido de otras gramáticas al
    // encoded id de su idioma (el Registry solo consulta los que apliquen).
    const embeddedLanguages: Record<string, number> = {};
    for (const [otherScope, other] of grammarByScope) {
      if (otherScope === scopeName || !other.language) continue;
      embeddedLanguages[otherScope] = monaco.languages.getEncodedLanguageId(other.language);
    }
    await registry.loadGrammarWithConfiguration(scopeName, encodedId, { embeddedLanguages });
    monaco.languages.setTokensProvider(languageId, makeEncodedProvider(scopeName, encodedId));
  } catch (e) {
    console.error(`[grammars] no se pudo conectar ${scopeName} → ${languageId}:`, e);
  }
}

/**
 * EncodedTokensProvider manual: usa `tokenizeLine2` de monaco-textmate y
 * re-compacta los metadatos al layout de Monaco (ver cabecera del archivo).
 */
function makeEncodedProvider(
  scopeName: string,
  encodedLangId: number
): monaco.languages.EncodedTokensProvider {
  const initialState = INITIAL as unknown as monaco.languages.IState;
  return {
    getInitialState: () => initialState,
    tokenizeEncoded(
      line: string,
      state: monaco.languages.IState
    ): monaco.languages.IEncodedLineTokens {
      const grammar = registry?.grammarForScopeName(scopeName);
      if (!grammar) return { tokens: new Uint32Array(0), endState: state };
      const tm = grammar.tokenizeLine2(line, state as unknown as StackElement);
      return {
        tokens: remapTokenMetadata(tm.tokens, encodedLangId),
        endState: tm.ruleStack as unknown as monaco.languages.IState,
      };
    },
  };
}

/** Campo foreground de Monaco: 9 bits desde el bit 15. */
const MONACO_FG_MAX = 0x1ff;

function remapTokenMetadata(tokens: Uint32Array, encodedLangId: number): Uint32Array {
  const out = new Uint32Array(tokens.length);
  for (let i = 0; i + 1 < tokens.length; i += 2) {
    const m = tokens[i + 1];
    const tokenType = (m >>> 8) & 0x7; // TextMate: Other 0 / Comment 1 / String 2 / RegEx 4
    const fontStyle = (m >>> 11) & 0x7; // Italic 1 / Bold 2 / Underline 4 (mismos bits)
    const fg = (m >>> 14) & 0x1ff;
    const bg = (m >>> 23) & 0x1ff;
    // RegEx TextMate (4) → RegEx Monaco (3); el campo Monaco tiene 2 bits.
    const tokenTypeMonaco = tokenType === 4 ? 3 : tokenType & 0x3;
    // Foreground: ids de color TextMate desplazados a la zona del mapa
    // mergeado; 0 = sin color se queda en 0.
    const fgMonaco = fg ? Math.min(fg + monacoColorBase, MONACO_FG_MAX) : 0;
    // Background: el campo de Monaco es de 8 bits y el desplazamiento no
    // cabe; dejamos el id tal cual (0 = sin color = fondo por defecto).
    const bgMonaco = bg & 0xff;
    out[i] = tokens[i];
    out[i + 1] =
      (encodedLangId | (tokenTypeMonaco << 8) | (fontStyle << 11) | (fgMonaco << 15) | (bgMonaco << 24)) >>>
      0;
  }
  return out;
}

// ---------------------------------------------------------------------------
// Color map mergeado (tema de Monaco + colores del Registry TextMate)
// ---------------------------------------------------------------------------

function snapshotMonacoBaseColors(): void {
  if (colorMapApplied && monacoBaseColors) return; // el registro ya lleva nuestro override
  const raw = internalTokenizationRegistry?.getColorMap?.();
  if (!Array.isArray(raw) || raw.length <= 1) return;
  monacoBaseColors = raw.map((c, i) => (i === 0 || c == null ? null : String(c)));
  monacoColorBase = Math.max(monacoBaseColors.length, 256);
}

function updateColorMap(): void {
  if (!registry) return;
  snapshotMonacoBaseColors();
  const tmColors = registry.getColorMap();
  // Sin mapa base de Monaco (snapshot no disponible) no pisamos el color map:
  // los tokens de extensiones salen monótonos pero los idiomas Monarch
  // conservan sus colores.
  if (!monacoBaseColors || monacoBaseColors.length <= 1) return;
  // Sin tema TextMate real (solo los 2 colores por defecto) tampoco aporta.
  if (!Array.isArray(tmColors) || tmColors.length <= 3) return;
  // El campo foreground de Monaco tiene 9 bits (0..511): los ids TextMate
  // deben caber por encima de los de Monaco sin solaparse.
  let base = monacoColorBase;
  if (base + tmColors.length - 1 > MONACO_FG_MAX) {
    base = MONACO_FG_MAX + 1 - tmColors.length;
    if (base < monacoBaseColors.length) {
      console.warn("[grammars] color map TextMate demasiado grande para el offset");
      return;
    }
  }
  const merged = monacoBaseColors.slice();
  merged.length = Math.max(merged.length, base + tmColors.length);
  // El id 0 del mapa TextMate es "sin color" y nunca lo usamos (el remap deja
  // fg/bg = 0); ponemos un placeholder para mantener el array denso.
  merged[base] = "#000000";
  for (let i = 1; i < tmColors.length; i++) {
    const color = tmColors[i];
    merged[base + i] = color == null ? null : String(color);
  }
  // setColorMap hace Color.fromHex de cada entrada ≥ 1: debe ser densa.
  for (let i = 1; i < merged.length; i++) {
    if (!merged[i]) {
      console.warn("[grammars] color map con huecos, no se aplica el override");
      return;
    }
  }
  monacoColorBase = base;
  colorMapApplied = true;
  monaco.languages.setColorMap(merged as unknown as string[]);
}

// ---------------------------------------------------------------------------
// Tema de extensión con tokenColors (reglas TextMate reales)
// ---------------------------------------------------------------------------

function onExtTheme(payload: ExtThemePayload): void {
  if (!registry || !Array.isArray(payload?.tokenColors) || !payload.tokenColors.length) return;
  const settings: Array<{ scope?: string | string[]; settings: Record<string, unknown> }> = [];
  const colors = payload.colors ?? {};
  if (colors["editor.foreground"] || colors["editor.background"]) {
    settings.push({
      scope: "",
      settings: {
        foreground: colors["editor.foreground"],
        background: colors["editor.background"],
      },
    });
  }
  for (const rule of payload.tokenColors) {
    const scope = rule.scope ?? rule.token;
    if (!scope) continue;
    settings.push({
      scope,
      settings: {
        foreground: rule.foreground,
        background: rule.background,
        fontStyle: rule.fontStyle,
      },
    });
  }
  if (settings.length <= 1) return;
  registry.setTheme({ name: payload.name, settings });
  // Re-conectar todos los proveedores para re-tokenizar con el tema nuevo.
  void wireAll();
}

// ---------------------------------------------------------------------------
// Init
// ---------------------------------------------------------------------------

/**
 * Inicializa el puente TextMate → Monaco: carga el WASM de onigasm, crea el
 * Registry de monaco-textmate, escucha los eventos del extension host y
 * conecta las gramáticas recibidas (también las que lleguen antes del init).
 *
 * Idempotente: llamadas posteriores devuelven la misma promesa.
 */
export async function initGrammarBridge(): Promise<void> {
  if (initPromise) return initPromise;
  initPromise = (async () => {
    await loadWASM("/onigasm.wasm");
    try {
      // Ruta interna ESM de monaco (sin typings) para leer el color map del
      // tema activo sin pisarlo. Si falla la resolución, seguimos sin override.
      // @ts-expect-error monaco no expone typings para esta subruta
      const mod = await import("monaco-editor/editor/common/languages.js");
      internalTokenizationRegistry = mod?.TokenizationRegistry ?? null;
    } catch {
      internalTokenizationRegistry = null;
    }
    registry = createRegistry();
    await listen<ExtGrammarPayload>("ext-grammar", (ev) => onGrammar(ev.payload));
    await listen<ExtGrammarLanguagePayload>("ext-grammar-language", (ev) =>
      onGrammarLanguage(ev.payload)
    );
    void listen<ExtThemePayload>("ext-theme", (ev) => onExtTheme(ev.payload));
    initDone = true;
    // Gramáticas que llegaron antes de terminar el init.
    await wireAll();
  })();
  return initPromise;
}
