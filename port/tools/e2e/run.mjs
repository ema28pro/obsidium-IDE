// Runner E2E de Obsidium: ejecuta escenarios uno por uno y genera .e2e/report.md.
import fs from 'node:fs';
import path from 'node:path';
import {
  AssertionError,
  E2E_DIR,
  createScenarioContext,
  killAllTracked,
} from './harness.mjs';
import { diffExternalChange, stageTwoHunks } from './scenarios/git.mjs';
import { commitMessage, commitMessageExtension, commitMessageLarge } from './scenarios/commit-message.mjs';
import { gitReadsInRust } from './scenarios/git-rust.mjs';
import { gitRepositories, gitSmartCommit } from './scenarios/git-repositories.mjs';
import { jsDebug } from './scenarios/js-debug.mjs';
import { saveWorkspaceAs, externalSaveConflict } from './scenarios/workspace-save.mjs';
import { encodings, altgrAndSpanish, deadBacktick, longLineJson } from './scenarios/editor.mjs';
import { terminalProfiles, terminalSurvives, terminalReload } from './scenarios/terminal.mjs';
import { importResume, nativeWindow } from './scenarios/native-window.mjs';
import { reconnect } from './scenarios/reconnect.mjs';
import { webviewLocalhost } from './scenarios/webview-localhost.mjs';
import { extensionUninstall } from './scenarios/extensions.mjs';
import { userFiles, userFilesFailed } from './scenarios/user-files.mjs';
import { openFiles } from './scenarios/open-files.mjs';
import { secretsPersist } from './scenarios/secrets.mjs';
import { fileOps, findInFiles } from './scenarios/files-search.mjs';
import { markdownPreview, settingsAndKeybindings } from './scenarios/ui.mjs';
import { builtinActivation } from './scenarios/builtin-activation.mjs';
import { builtinPanel, copilotPanel, disableAll, themePack } from './scenarios/builtin-panel.mjs';
import { copilotCompletionsOnly, copilotModeEntries, copilotSuggestion } from './scenarios/copilot-mode.mjs';
import { webHostIdle, webHostNeeded } from './scenarios/web-extension-host.mjs';
import { jsonLanguage } from './scenarios/json.mjs';
import { frameworks, typescript7 } from './scenarios/typescript.mjs';
import { realExtensionScenarios } from './scenarios/real-extensions.mjs';

const TIMEOUT_MS = 60_000;

const ALL_SCENARIOS = [
  diffExternalChange,
  stageTwoHunks,
  commitMessage,
  commitMessageExtension,
  commitMessageLarge,
  gitRepositories,
  gitSmartCommit,
  gitReadsInRust,
  jsDebug,
  saveWorkspaceAs,
  externalSaveConflict,
  encodings,
  altgrAndSpanish,
  deadBacktick,
  terminalProfiles,
  terminalSurvives,
  terminalReload,
  importResume,
  nativeWindow,
  reconnect,
  webviewLocalhost,
  extensionUninstall,
  userFiles,
  userFilesFailed,
  openFiles,
  secretsPersist,
  fileOps,
  markdownPreview,
  findInFiles,
  longLineJson,
  settingsAndKeybindings,
  builtinActivation, jsonLanguage,
  typescript7, ...frameworks,
  webHostIdle,
  webHostNeeded,
  builtinPanel,
  copilotPanel,
  themePack,
  disableAll,
  copilotCompletionsOnly,
  copilotSuggestion,
  copilotModeEntries,
  ...realExtensionScenarios,
];

function parseArgs(argv) {
  let only = null;
  let list = false;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--list') list = true;
    else if (a === '--only') {
      const raw = argv[++i];
      if (!raw) throw new Error('Falta valor para --only');
      only = raw.split(',').map((s) => s.trim()).filter(Boolean);
    } else {
      throw new Error(`Argumento desconocido: ${a}`);
    }
  }
  return { only, list };
}

function writeReport(allScenarios) {
  fs.mkdirSync(E2E_DIR, { recursive: true });
  const rows = [];
  const details = [];
  for (const sc of allScenarios) {
    const resPath = path.join(E2E_DIR, sc.id, 'result.json');
    if (!fs.existsSync(resPath)) {
      rows.push(`| ${sc.id} | ${sc.lesson} | PENDING | - | - |`);
      continue;
    }
    const r = JSON.parse(fs.readFileSync(resPath, 'utf8'));
    const dur = `${(r.durationMs / 1000).toFixed(1)}s`;
    const msg = (r.detail || 'OK').replace(/\|/g, '\\|').replace(/\r?\n/g, ' ').slice(0, 160);
    rows.push(`| ${sc.id} | ${sc.lesson} | **${r.status}** | ${dur} | ${msg} |`);
    details.push(`## ${sc.id} (${r.status})\n`);
    details.push(`- Leccion: ${sc.lesson}`);
    details.push(`- Titulo: ${sc.title}`);
    details.push(`- Duracion: ${dur}`);
    details.push(`- Captura: \`.e2e/${sc.id}/shot.png\``);
    if (r.detail) details.push(`- Resultado: ${r.detail}`);
    if (r.notes?.length) {
      details.push('- Notas:');
      for (const n of r.notes) details.push(`  - ${n}`);
    }
    if (r.consoleErrors?.length) {
      details.push('- Consola (muestra):');
      for (const c of r.consoleErrors.slice(0, 10)) details.push(`  - \`${c}\``);
    }
    if (r.serverStderr?.length) {
      details.push('- Servidor stderr (ultimas lineas):');
      for (const s of r.serverStderr.slice(-15)) details.push(`  - \`${s}\``);
    }
    details.push('');
  }
  const md = [
    '# Reporte E2E de Obsidium',
    '',
    '| Escenario | Leccion | Estado | Tiempo | Detalle |',
    '|---|---|---|---|---|',
    ...rows,
    '',
    ...details,
  ].join('\n');
  fs.writeFileSync(path.join(E2E_DIR, 'report.md'), md, 'utf8');
}

async function runScenario(sc) {
  console.log(`\n=== [${sc.id}] ${sc.title} (${sc.lesson}) ===`);
  const t0 = Date.now();
  const ctx = createScenarioContext(sc.id);
  let status = 'PASS';
  let detail = '';

  let timer;
  try {
    await Promise.race([
      sc.run(ctx),
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`Timeout de ${(sc.timeoutMs ?? TIMEOUT_MS) / 1000}s excedido`)), sc.timeoutMs ?? TIMEOUT_MS);
      }),
    ]);
    // Asegurar que existe shot.png
    const shotPath = path.join(ctx.baseDir, 'shot.png');
    if (!fs.existsSync(shotPath)) {
      try { await ctx.snap('shot.png'); } catch {}
    }
  } catch (err) {
    try { await ctx.snap('shot.png'); } catch {}
    if (err instanceof AssertionError) {
      status = 'FAIL';
      detail = err.message;
    } else {
      status = 'ERROR';
      detail = err?.stack ? `${err.message} | ${err.stack.split('\n')[1]?.trim() || ''}` : String(err);
    }
  } finally {
    clearTimeout(timer);
    const logs = ctx.getLogs();
    await ctx.cleanup();
    const durationMs = Date.now() - t0;
    const record = {
      id: sc.id,
      lesson: sc.lesson,
      title: sc.title,
      status,
      durationMs,
      detail,
      notes: ctx.notes,
      consoleErrors: logs.consoleErrors,
      serverStderr: logs.serverStderr,
      timestamp: new Date().toISOString(),
    };
    fs.writeFileSync(path.join(ctx.baseDir, 'result.json'), JSON.stringify(record, null, 2), 'utf8');
    console.log(`=> ${sc.id}: ${status} (${(durationMs / 1000).toFixed(1)}s)${detail ? ' - ' + detail : ''}`);
    // En GitHub los registros piden cuenta; los avisos no.
    if (process.env.GITHUB_ACTIONS) {
      const text = [`${status} en ${(durationMs / 1000).toFixed(0)} s`, detail, ...ctx.notes, ...(status === 'PASS' ? [] : [...logs.consoleErrors.slice(0, 8), ...logs.serverStderr.slice(-8)])].filter(Boolean).join('\n').slice(0, 3400);
      console.log(`::${status === 'PASS' ? 'notice' : 'warning'} title=${sc.id}::${text.replaceAll('%', '%25').replaceAll('\r', '').replaceAll('\n', '%0A')}`);
    }
    if (status !== 'PASS') {
      if (logs.consoleErrors.length) console.log('   consola:', logs.consoleErrors.slice(0, 6).join('\n   '));
      if (logs.serverStderr.length) console.log('   server stderr:', logs.serverStderr.slice(-10).join('\n   '));
    }
    return record;
  }
}

const { only, list } = parseArgs(process.argv.slice(2));

if (list) {
  for (const sc of ALL_SCENARIOS) {
    console.log(`${sc.id}\t${sc.lesson}\t${sc.title}`);
  }
  process.exit(0);
}

let selected = ALL_SCENARIOS;
if (only) {
  selected = only.map((id) => {
    const found = ALL_SCENARIOS.find((s) => s.id === id);
    if (!found) throw new Error(`Escenario no encontrado: ${id}`);
    return found;
  });
}

fs.mkdirSync(E2E_DIR, { recursive: true });
let hasFailure = false;
for (const sc of selected) {
  const res = await runScenario(sc);
  if (res.status !== 'PASS') hasFailure = true;
  writeReport(ALL_SCENARIOS);
}

killAllTracked();
process.exit(hasFailure ? 1 : 0);
