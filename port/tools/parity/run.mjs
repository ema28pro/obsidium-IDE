// Ejecuta la suite vscode-api-tests en VS Code y/o Obsidium y compara resultados.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { buildSuite, prepareWorkspace } from './build.mjs';
import { generateReport, readJsonl } from './report.mjs';

const WORKTREE = path.resolve(import.meta.dirname, '../../..');
const PARITY_DIR = path.join(WORKTREE, '.parity');
const EXT_DIR = path.join(PARITY_DIR, 'ext');
const TESTS_DIR = path.join(EXT_DIR, 'out/singlefolder-tests');
const OBSIDIUM_ROOT = process.env.OBSIDIUM_ROOT || 'C:/Users/usuario/Desktop/obsidium';
const CODE_EXE = path.join(process.env.LOCALAPPDATA || '', 'Programs/Microsoft VS Code/Code.exe');
const EDGE_EXE = 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const trackedPids = new Set();

function killTree(pid) {
  if (!pid) return;
  trackedPids.delete(pid);
  try {
    spawnSync('taskkill', ['/PID', String(pid), '/T', '/F'], { stdio: 'ignore' });
  } catch {}
}

function killAll() {
  for (const pid of [...trackedPids]) killTree(pid);
}

process.on('SIGINT', () => { killAll(); process.exit(130); });
process.on('SIGTERM', () => { killAll(); process.exit(143); });
process.on('exit', () => { killAll(); });

function parseArgs(argv) {
  let side = 'both';
  let only = [];
  let minutes = 5;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--side') side = argv[++i];
    else if (a === '--only') only = argv[++i].split(',').map((s) => s.trim()).filter(Boolean);
    else if (a === '--minutes') minutes = Number(argv[++i]);
    else throw new Error(`Argumento desconocido: ${a}`);
  }
  if (!['vscode', 'obsidium', 'both'].includes(side)) throw new Error(`--side invalido: ${side}`);
  if (!Number.isFinite(minutes) || minutes <= 0) throw new Error(`--minutes invalido: ${minutes}`);
  return { side, only, timeoutMs: Math.round(minutes * 60 * 1000) };
}

function cleanEnv() {
  const env = { ...process.env };
  for (const k of Object.keys(env)) {
    if (k.startsWith('VSCODE_') || k === 'ELECTRON_RUN_AS_NODE' || k === 'NODE_OPTIONS') delete env[k];
  }
  return env;
}

function toUriPath(p) {
  const s = path.resolve(p).replace(/\\/g, '/');
  return /^[A-Za-z]:/.test(s) ? '/' + s[0].toLowerCase() + s.slice(1) : s;
}

function writeOutConfig(outPath) {
  fs.rmSync(outPath, { force: true });
  fs.rmSync(outPath + '.done', { force: true });
  fs.writeFileSync(path.join(EXT_DIR, 'out-path.json'), JSON.stringify(outPath));
}

async function runVscode(timeoutMs) {
  const wsDir = path.join(PARITY_DIR, 'ws-vscode');
  const userDataDir = path.join(PARITY_DIR, 'vscode-user-data');
  const extInstallDir = path.join(PARITY_DIR, 'vscode-extensions');
  const outPath = path.join(PARITY_DIR, 'vscode.jsonl');
  const donePath = outPath + '.done';

  prepareWorkspace(wsDir);
  fs.rmSync(userDataDir, { recursive: true, force: true });
  fs.rmSync(extInstallDir, { recursive: true, force: true });
  fs.mkdirSync(path.join(userDataDir, 'User'), { recursive: true });
  fs.mkdirSync(extInstallDir, { recursive: true });
  fs.writeFileSync(path.join(userDataDir, 'User/settings.json'), JSON.stringify({
    'chat.notifyWindowOnConfirmation': 'off',
    'chat.notifyWindowOnResponseReceived': 'off',
  }, null, 2));
  writeOutConfig(outPath);

  const args = [
    wsDir,
    `--user-data-dir=${userDataDir}`,
    `--extensions-dir=${extInstallDir}`,
    `--extensionDevelopmentPath=${EXT_DIR}`,
    `--extensionTestsPath=${TESTS_DIR}`,
    '--enable-proposed-api=vscode.vscode-api-tests',
    '--disable-workspace-trust',
    '--skip-welcome',
    '--skip-release-notes',
    '--disable-updates',
    '--disable-telemetry',
    '--disable-experiments',
    '--no-cached-data',
    '--use-inmemory-secretstorage',
    '--disable-extensions',
  ];

  console.log('[vscode] iniciando...');
  const t0 = Date.now();
  const child = spawn(CODE_EXE, args, { env: cleanEnv(), stdio: ['ignore', 'pipe', 'pipe'] });
  trackedPids.add(child.pid);
  let logs = '';
  child.stdout.on('data', (d) => { logs += d; });
  child.stderr.on('data', (d) => { logs += d; });

  let exited = false;
  let exitCode = null;
  child.on('exit', (code) => { exited = true; exitCode = code; });

  const deadline = Date.now() + timeoutMs;
  try {
    while (!exited && Date.now() < deadline) {
      if (fs.existsSync(donePath)) {
        await sleep(1500);
        break;
      }
      await sleep(250);
    }
    const timedOut = !exited && !fs.existsSync(donePath);
    const results = readJsonl(outPath);
    console.log(`[vscode] fin en ${((Date.now() - t0) / 1000).toFixed(1)}s, tests=${results.length}, exit=${exitCode}${timedOut ? ' (TIMEOUT)' : ''}`);
    if (results.length === 0 && logs.trim()) {
      console.log('[vscode] salida:\n' + logs.slice(-2000));
    }
  } finally {
    killTree(child.pid);
  }
}

async function runObsidium(timeoutMs) {
  const wsDir = path.join(PARITY_DIR, 'ws-obsidium');
  const dataDir = path.join(PARITY_DIR, 'obsidium-data');
  const edgeDir = path.join(PARITY_DIR, 'edge-profile');
  const outPath = path.join(PARITY_DIR, 'obsidium.jsonl');
  const donePath = outPath + '.done';

  prepareWorkspace(wsDir);
  fs.rmSync(dataDir, { recursive: true, force: true });
  fs.rmSync(edgeDir, { recursive: true, force: true });
  fs.mkdirSync(dataDir, { recursive: true });
  fs.mkdirSync(edgeDir, { recursive: true });
  writeOutConfig(outPath);

  const serverExe = path.join(OBSIDIUM_ROOT, 'target/debug/workbench-server.exe');
  const srvArgs = [
    '--workbench', path.join(OBSIDIUM_ROOT, 'out-workbench'),
    '--exthost', path.join(OBSIDIUM_ROOT, 'out-exthost/bootstrap-exthost.js'),
    '--data', dataDir,
    '--disable-workspace-trust',
    wsDir,
  ];

  console.log('[obsidium] iniciando servidor...');
  const t0 = Date.now();
  const srv = spawn(serverExe, srvArgs, { env: cleanEnv(), stdio: ['ignore', 'pipe', 'pipe'] });
  trackedPids.add(srv.pid);
  let srvLog = '';
  srv.stderr.on('data', (d) => { srvLog += d; });

  let edge = null;
  const cons = [];
  try {
    const baseUrl = await new Promise((resolve, reject) => {
      let buf = '';
      srv.stdout.on('data', (d) => {
        buf += d;
        if (buf.includes('\n')) resolve(buf.trim());
      });
      srv.on('exit', (c) => reject(new Error(`workbench-server salio (${c}): ${srvLog}`)));
      setTimeout(() => reject(new Error('timeout esperando URL de workbench-server')), 15000);
    });

    const authority = new URL(baseUrl).host;
    const extUri = `vscode-remote://${authority}${toUriPath(EXT_DIR)}`;
    const testsUri = `vscode-remote://${authority}${toUriPath(TESTS_DIR)}`;
    const payload = [
      ['extensionDevelopmentPath', extUri],
      ['extensionTestsPath', testsUri],
      ['enableProposedApi', ''],
      ['skipWelcome', 'true'],
    ];
    const targetUrl = `${baseUrl}&payload=${encodeURIComponent(JSON.stringify(payload))}`;

    edge = spawn(EDGE_EXE, [
      '--headless=new',
      '--remote-debugging-port=0',
      `--user-data-dir=${edgeDir}`,
      '--window-size=1280,820',
      '--no-first-run',
      'about:blank',
    ], { stdio: 'ignore' });
    trackedPids.add(edge.pid);

    let port = null;
    for (let i = 0; i < 100 && !port; i++) {
      await sleep(100);
      try {
        port = fs.readFileSync(path.join(edgeDir, 'DevToolsActivePort'), 'utf8').split('\n')[0].trim();
      } catch {}
    }
    if (!port) throw new Error('No se obtuvo puerto CDP de Edge');

    const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
    const page = pages.find((x) => x.type === 'page');
    const ws = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });

    let id = 0;
    const wait = new Map();
    let autoExit = null;
    ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.id) { wait.get(m.id)?.(m.result ?? m.error); wait.delete(m.id); return; }
      if (m.method === 'Runtime.bindingCalled' && m.params.name === '__codeExit') {
        autoExit = m.params.payload;
      }
      if (m.method === 'Runtime.consoleAPICalled' && ['error', 'warning'].includes(m.params.type)) {
        cons.push(m.params.type + ': ' + m.params.args.map((a) => a.value ?? a.description ?? '').join(' ').slice(0, 400));
      }
      if (m.method === 'Runtime.exceptionThrown') {
        cons.push('EXC ' + (m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text).slice(0, 500));
      }
      if (m.method === 'Network.responseReceived' && m.params.response.status >= 400) {
        cons.push('HTTP ' + m.params.response.status + ' ' + m.params.response.url.replace(/tkn=\w+/, '').slice(0, 200));
      }
    };
    const cdp = (method, params = {}) => new Promise((r) => {
      wait.set(++id, r);
      ws.send(JSON.stringify({ id, method, params }));
    });

    await cdp('Runtime.enable');
    await cdp('Network.enable');
    await cdp('Page.enable');
    await cdp('Runtime.addBinding', { name: '__codeExit' });
    await cdp('Page.addScriptToEvaluateOnNewDocument', {
      source: 'window.codeAutomationExit = (code) => window.__codeExit(String(code));',
    });

    await cdp('Page.navigate', { url: targetUrl });

    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline && autoExit === null && !fs.existsSync(donePath)) {
      await sleep(300);
    }
    if (fs.existsSync(donePath)) await sleep(1000);

    const results = readJsonl(outPath);
    const timedOut = autoExit === null && !fs.existsSync(donePath);
    console.log(`[obsidium] fin en ${((Date.now() - t0) / 1000).toFixed(1)}s, tests=${results.length}, codeExit=${autoExit}${timedOut ? ' (TIMEOUT)' : ''}`);
    if (results.length === 0 || timedOut) {
      console.log('[obsidium] consola:\n' + [...new Set(cons)].slice(0, 30).join('\n'));
      console.log('[obsidium] servidor:\n' + [...new Set(srvLog.split(/\r?\n/).filter(Boolean))].slice(-40).join('\n'));
    }
    try { ws.close(); } catch {}
  } finally {
    if (edge) killTree(edge.pid);
    killTree(srv.pid);
  }
}

const { side, only, timeoutMs } = parseArgs(process.argv.slice(2));
fs.mkdirSync(PARITY_DIR, { recursive: true });
const built = await buildSuite(EXT_DIR, only);
console.log(`[build] ${built.length} archivo(s) compilado(s) en ${EXT_DIR}`);

const sides = side === 'both' ? ['vscode', 'obsidium'] : [side];
if (sides.includes('vscode')) await runVscode(timeoutMs);
if (sides.includes('obsidium')) await runObsidium(timeoutMs);
generateReport(PARITY_DIR, sides);
process.exit(0);
