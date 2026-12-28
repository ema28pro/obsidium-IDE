// Infraestructura de pruebas E2E: servidor Obsidium, Edge headless por CDP y utilidades.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

export const WORKTREE = path.resolve(import.meta.dirname, '../../..');
export const E2E_DIR = path.join(WORKTREE, '.e2e');
export const OBSIDIUM_ROOT = process.env.OBSIDIUM_ROOT || WORKTREE;
export const EDGE_EXE = 'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe';
export const SERVER_EXE = path.join(OBSIDIUM_ROOT, 'target/debug/workbench-server.exe');
export const WORKBENCH_DIR = path.join(OBSIDIUM_ROOT, 'out-workbench');
export const EXTHOST_ENTRY = path.join(OBSIDIUM_ROOT, 'out-exthost/bootstrap-exthost.js');

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Error de asercion para distinguir FAIL de producto frente a ERROR del test.
export class AssertionError extends Error {
  constructor(message) {
    super(message);
    this.name = 'AssertionError';
  }
}

export function fail(msg) {
  throw new AssertionError(msg);
}

export function assert(cond, msg) {
  if (!cond) throw new AssertionError(msg);
}

export function assertEq(got, expected, label = 'valor') {
  if (got !== expected) {
    throw new AssertionError(`${label}: esperado ${JSON.stringify(expected)}, obtenido ${JSON.stringify(got)}`);
  }
}

// Instala una extension de prueba y devuelve su carpeta. Hay que hacerlo antes de arrancar: el servidor lee las extensiones al empezar.
export function installTestExtension(ctx, name, code, manifest = { main: './extension.js', extensionKind: ['workspace'] }) {
  const dir = path.join(ctx.dataDir, 'extensions', `obsidium-e2e.${name}-0.0.1`);
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({
    name, publisher: 'obsidium-e2e', version: '0.0.1', engines: { vscode: '*' }, activationEvents: ['onStartupFinished'],
    capabilities: { untrustedWorkspaces: { supported: true } }, ...manifest,
  }));
  fs.writeFileSync(path.join(dir, 'extension.js'), code);
  return dir;
}

export const RELOAD_NOTICE = `[...document.querySelectorAll('.notification-toast')].some(e => e.textContent.includes('Reload the window'))`;
// VS Code dibuja unos menus dentro de .shadow-root-host y otros fuera.
export const menuItem = text => `[document, ...[...document.querySelectorAll('.shadow-root-host')].map(h => h.shadowRoot)].flatMap(r => [...(r?.querySelectorAll('.monaco-menu .action-item') ?? [])]).find(e => e.textContent.trim() === '${text}')`;

const trackedPids = new Set();

export function killTree(pid) {
  if (!pid) return;
  trackedPids.delete(pid);
  try {
    spawnSync('taskkill', ['/PID', String(pid), '/T', '/F'], { stdio: 'ignore' });
  } catch {}
}

export function killAllTracked() {
  for (const pid of [...trackedPids]) killTree(pid);
}

process.on('SIGINT', () => { killAllTracked(); process.exit(130); });
process.on('SIGTERM', () => { killAllTracked(); process.exit(143); });
process.on('exit', () => { killAllTracked(); });

function cleanEnv() {
  const env = { ...process.env };
  for (const k of Object.keys(env)) {
    if (k.startsWith('VSCODE_') || k === 'ELECTRON_RUN_AS_NODE' || k === 'NODE_OPTIONS') delete env[k];
  }
  // Los espacios de prueba viven dentro del repo: sin esto Git encuentra el de arriba y pide confianza.
  env.GIT_CEILING_DIRECTORIES = E2E_DIR.replaceAll('\\', '/');
  return env;
}

export function runGit(args, cwd, { check = true } = {}) {
  const r = spawnSync('git', args, { cwd, encoding: 'utf8', env: cleanEnv() });
  if (r.error) throw r.error;
  if (check && r.status !== 0) {
    throw new Error(`git ${args.join(' ')} fallo (${r.status}): ${r.stderr || r.stdout}`);
  }
  return r;
}

export function rmDirSafe(dir) {
  for (let i = 0; i < 6; i++) {
    try {
      fs.rmSync(dir, { recursive: true, force: true });
      return;
    } catch {
      spawnSync('cmd', ['/c', 'timeout', '/t', '1', '/nobreak'], { stdio: 'ignore' });
    }
  }
  try { fs.rmSync(dir, { recursive: true, force: true }); } catch {}
}

// Crea el contexto aislado de un escenario bajo .e2e/<id>/.
export function createScenarioContext(scenarioId, { edgeArgs = [] } = {}) {
  const baseDir = path.join(E2E_DIR, scenarioId);
  rmDirSafe(baseDir);
  const wsDir = path.join(baseDir, 'ws');
  const dataDir = path.join(baseDir, 'data');
  const edgeDir = path.join(baseDir, 'edge-profile');
  fs.mkdirSync(wsDir, { recursive: true });
  fs.mkdirSync(dataDir, { recursive: true });
  fs.mkdirSync(edgeDir, { recursive: true });

  const notes = [];
  const consoleLogs = [];
  let serverStderr = '';
  let srv = null;
  let edge = null;
  let ws = null;
  let cdpPort = null;
  let baseUrl = null;
  let cdpId = 0;
  const pending = new Map();
  let closed = false;

  const note = (msg) => {
    notes.push(String(msg));
    console.log(`  [${scenarioId}] ${msg}`);
  };

  async function startServer(folderArg = wsDir, { port } = {}) {
    if (srv) {
      killTree(srv.pid);
      srv = null;
      await sleep(400);
    }
    const args = [
      '--workbench', WORKBENCH_DIR,
      '--exthost', EXTHOST_ENTRY,
      '--data', dataDir,
    ];
    if (port) args.push('--port', String(port));
    if (folderArg) args.push(folderArg);
    srv = spawn(SERVER_EXE, args, { env: cleanEnv(), stdio: ['ignore', 'pipe', 'pipe'] });
    trackedPids.add(srv.pid);
    srv.stderr.on('data', (d) => { serverStderr += d.toString('utf8'); });

    baseUrl = await new Promise((resolve, reject) => {
      let buf = '';
      const timer = setTimeout(() => reject(new Error('timeout esperando URL del servidor')), 15000);
      srv.stdout.on('data', (d) => {
        buf += d.toString('utf8');
        if (buf.includes('\n')) {
          clearTimeout(timer);
          resolve(buf.trim().split(/\r?\n/)[0].trim());
        }
      });
      srv.on('exit', (code) => {
        clearTimeout(timer);
        reject(new Error(`workbench-server salio (${code}): ${serverStderr.slice(-800)}`));
      });
    });
    return baseUrl;
  }

  async function stopServer() {
    if (srv) {
      killTree(srv.pid);
      srv = null;
      await sleep(500);
    }
  }

  function cdp(method, params = {}, timeoutMs = 15000) {
    if (!ws || ws.readyState !== WebSocket.OPEN) {
      return Promise.reject(new Error(`CDP no conectado (${method})`));
    }
    return new Promise((resolve, reject) => {
      const id = ++cdpId;
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`timeout CDP en ${method}`));
      }, timeoutMs);
      pending.set(id, (res, err) => {
        clearTimeout(timer);
        if (err) reject(new Error(`CDP ${method}: ${err.message || JSON.stringify(err)}`));
        else resolve(res);
      });
      ws.send(JSON.stringify({ id, method, params }));
    });
  }

  async function startEdge() {
    edge = spawn(EDGE_EXE, [
      '--headless=new',
      '--remote-debugging-port=0',
      `--user-data-dir=${edgeDir}`,
      '--window-size=1280,820',
      '--no-first-run',
      '--disable-gpu-sandbox',
      ...edgeArgs,
      'about:blank',
    ], { stdio: 'ignore' });
    trackedPids.add(edge.pid);

    cdpPort = null;
    for (let i = 0; i < 120 && !cdpPort; i++) {
      await sleep(100);
      try {
        cdpPort = fs.readFileSync(path.join(edgeDir, 'DevToolsActivePort'), 'utf8').split(/\r?\n/)[0].trim();
      } catch {}
    }
    if (!cdpPort) throw new Error('No se obtuvo puerto CDP de Edge');

    const targets = await (await fetch(`http://127.0.0.1:${cdpPort}/json`)).json();
    const page = targets.find((x) => x.type === 'page');
    if (!page) throw new Error('No se encontro pagina CDP en Edge');

    ws = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => {
      ws.onopen = resolve;
      ws.onerror = (e) => reject(new Error(`WebSocket CDP error: ${e.message || e}`));
    });

    ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.id) {
        const cb = pending.get(m.id);
        pending.delete(m.id);
        if (cb) cb(m.result, m.error);
        return;
      }
      if (m.method === 'Runtime.consoleAPICalled' && ['error', 'warning'].includes(m.params.type)) {
        const txt = m.params.args.map((a) => a.value ?? a.description ?? '').join(' ').slice(0, 400);
        consoleLogs.push(`${m.params.type}: ${txt}`);
      }
      if (m.method === 'Runtime.exceptionThrown') {
        const ex = m.params.exceptionDetails;
        consoleLogs.push('EXC ' + (ex.exception?.description ?? ex.text ?? '').slice(0, 500));
      }
      if (m.method === 'Page.javascriptDialogOpening') {
        consoleLogs.push(`DIALOG(${m.params.type}): ${m.params.message}`);
        if (m.params.type === 'beforeunload') {
          ws.send(JSON.stringify({ id: ++cdpId, method: 'Page.handleJavaScriptDialog', params: { accept: true } }));
        }
      }
      if (m.method === 'Network.responseReceived' && m.params.response.status >= 400) {
        consoleLogs.push(`HTTP ${m.params.response.status} ${m.params.response.url.replace(/tkn=\w+/, '').slice(0, 200)}`);
      }
    };

    await cdp('Runtime.enable');
    await cdp('Network.enable');
    await cdp('Page.enable');
    // Sin esto la ventana sin pantalla nunca avisa de que tiene el foco, y Git lo espera para refrescar.
    await cdp('Emulation.setFocusEmulationEnabled', { enabled: true });
  }

  async function ev(expression, timeoutMs = 15000) {
    const r = await cdp('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, timeoutMs);
    if (r.exceptionDetails) {
      throw new Error(`JS error: ${r.exceptionDetails.exception?.description || r.exceptionDetails.text}`);
    }
    return r.result?.value;
  }

  async function until(check, timeoutMs = 12000, stepMs = 120) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (closed) throw new Error('contexto cerrado');
      const v = typeof check === 'function' ? await check() : await ev(check);
      if (v) return v;
      await sleep(stepMs);
    }
    return false;
  }

  async function key(k, code, vk, mod = 0, text = undefined) {
    const down = { type: 'keyDown', key: k, code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk, modifiers: mod };
    if (text !== undefined) {
      down.text = text;
      down.unmodifiedText = text;
    }
    await cdp('Input.dispatchKeyEvent', down);
    await cdp('Input.dispatchKeyEvent', { type: 'keyUp', key: k, code, windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk, modifiers: mod });
  }

  async function typeText(text) {
    await cdp('Input.insertText', { text });
  }

  async function clickPoint(x, y, { button = 'left', clickCount = 1 } = {}) {
    await cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
    for (let c = 1; c <= clickCount; c++) {
      await cdp('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button, clickCount: c });
      await cdp('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button, clickCount: c });
    }
  }

  async function dismissSpuriousTrustModal() {
    const pos = await ev(`(() => {
      const dlg = document.querySelector('.monaco-dialog-box');
      if (!dlg || !/Do you trust the authors/i.test(dlg.innerText) || !/obsidium/i.test(dlg.innerText)) return null;
      const btn = [...dlg.querySelectorAll('.monaco-button, a.monaco-text-button, button')].find(b => /Cancel/i.test(b.textContent.trim()));
      if (!btn) return null;
      const r = btn.getBoundingClientRect();
      return r.width > 0 ? [r.x + r.width / 2, r.y + r.height / 2] : null;
    })()`);
    if (pos) {
      await clickPoint(pos[0], pos[1]);
      await sleep(400);
      return true;
    }
    return false;
  }

  async function click(jsExpr, timeoutMs = 8000, opts = {}) {
    await dismissSpuriousTrustModal();
    const pos = await until(`(() => {
      const e = ${jsExpr};
      if (!e) return null;
      const b = e.getBoundingClientRect();
      return b.width > 0 && b.height > 0 ? [b.x + b.width / 2, b.y + b.height / 2] : null;
    })()`, timeoutMs);
    if (!pos) return false;
    await dismissSpuriousTrustModal();
    await clickPoint(pos[0], pos[1], opts);
    return true;
  }

  async function snap(filename = 'shot.png') {
    const outPath = path.isAbsolute(filename) ? filename : path.join(baseDir, filename);
    const { data } = await cdp('Page.captureScreenshot', { format: 'png' });
    fs.writeFileSync(outPath, Buffer.from(data, 'base64'));
    return outPath;
  }

  async function waitWorkbenchReady(timeoutMs = 20000) {
    const ok = await until(`!!document.querySelector('.monaco-workbench .part.statusbar')`, timeoutMs);
    if (!ok) throw new Error('El workbench no mostro la barra de estado a tiempo');
    await sleep(1000);
  }

  async function trustWorkspace() {
    const btnExpr = (re) => `[...document.querySelectorAll('.monaco-button, a.monaco-text-button, a.action-label')].find(e => ${re}.test(e.textContent.trim()) && e.getBoundingClientRect().width > 0)`;
    // Esperar un poco a que aparezca Restricted Mode o el dialogo de confianza
    const foundTrigger = await until(`(() => {
      if ([...document.querySelectorAll('.monaco-button, a.monaco-text-button')].some(e => /Yes, I trust/i.test(e.textContent.trim()) && e.getBoundingClientRect().width > 0)) return 'modal';
      if ([...document.querySelectorAll('.statusbar-item a')].some(e => /Restricted Mode/i.test(e.textContent) && e.getBoundingClientRect().width > 0)) return 'statusbar';
      return false;
    })()`, 6000);

    if (foundTrigger === 'modal') {
      await click(btnExpr('/Yes, I trust/i'), 3000);
      await sleep(1200);
      return true;
    }
    if (foundTrigger !== 'statusbar') return false;

    const clickedBadge = await click(`[...document.querySelectorAll('.statusbar-item a')].find(e => /Restricted Mode/i.test(e.textContent))`, 4000);
    if (!clickedBadge) return false;
    // En una ventana pequena el boton queda fuera de la vista: se pulsa por codigo.
    const clickedTrust = await until(`(() => { const b = ${btnExpr('/^Trust/i')}; b?.click(); return !!b; })()`, 5000);
    if (!clickedTrust) return false;
    await sleep(1200);
    await cdp('Page.reload');
    await sleep(1500);
    await waitWorkbenchReady();
    return true;
  }

  async function launch({ folderArg = wsDir, trust = true, urlTransform = null } = {}) {
    await startServer(folderArg);
    if (!edge) await startEdge();
    const targetUrl = urlTransform ? urlTransform(baseUrl) : baseUrl;
    await cdp('Page.navigate', { url: targetUrl });
    await waitWorkbenchReady();
    if (trust) await trustWorkspace();
    return targetUrl;
  }

  async function reload() {
    await cdp('Page.reload');
    await sleep(1800);
    const deadline = Date.now() + 20000;
    while (Date.now() < deadline) {
      if (closed) throw new Error('contexto cerrado');
      try {
        const ok = await ev(`!!document.querySelector('.monaco-workbench .part.statusbar')`, 3000);
        if (ok) {
          await sleep(800);
          return;
        }
      } catch {}
      await sleep(250);
    }
    throw new Error('El workbench no volvio tras recargar');
  }

  async function openInExplorer(name, timeoutMs = 10000) {
    const reSafe = name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const rowExpr = `[...document.querySelectorAll('.explorer-folders-view .monaco-list-row')].find(r => new RegExp('^\\\\s*' + ${JSON.stringify(reSafe)} + '\\\\s*$', 'i').test(r.innerText.split('\\n')[0].trim()) || new RegExp('\\\\b' + ${JSON.stringify(reSafe)} + '\\\\b', 'i').test(r.innerText))`;
    const ok = await click(rowExpr, timeoutMs, { clickCount: 2 });
    if (!ok) throw new Error(`No se encontro ${name} en el Explorador`);
    const tabOk = await until(`[...document.querySelectorAll('.tab')].some(e => new RegExp(${JSON.stringify(reSafe)}, 'i').test(e.innerText))`, timeoutMs);
    if (!tabOk) throw new Error(`No se abrio la pestana para ${name}`);
    await sleep(400);
  }

  async function quickOpen(name, timeoutMs = 10000) {
    await key('p', 'KeyP', 80, 2);
    const inp = await until(`!!document.querySelector('.quick-input-widget input')`, 5000);
    if (!inp) throw new Error('Quick Open no se abrio');
    await sleep(250);
    await typeText(name);
    const reSafe = name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const found = await until(`new RegExp(${JSON.stringify(reSafe)}, 'i').test(document.querySelector('.quick-input-list .monaco-list-row')?.innerText || '')`, timeoutMs);
    if (!found) throw new Error(`Quick Open no encontro ${name}`);
    await sleep(300);
    await key('Enter', 'Enter', 13, 0, '\r');
    const tabOk = await until(`[...document.querySelectorAll('.tab')].some(e => new RegExp(${JSON.stringify(reSafe)}, 'i').test(e.innerText))`, timeoutMs);
    if (!tabOk) throw new Error(`No se abrio la pestana para ${name}`);
    await sleep(500);
  }

  // La paleta no se actualiza sola: un comando que se registra tarde pide volver a abrirla.
  async function runCommand(label, matchRe = null, timeoutMs = 15000) {
    const deadline = Date.now() + timeoutMs;
    while (!(await tryCommand(label, matchRe))) {
      if (Date.now() > deadline) throw new Error(`Comando no encontrado en paleta: ${label}`);
      await key('Escape', 'Escape', 27, 0);
      await sleep(500);
    }
  }

  async function tryCommand(label, matchRe) {
    await dismissSpuriousTrustModal();
    await key('F1', 'F1', 112, 0);
    let inp = await until(`!!document.querySelector('.quick-input-widget input')`, 3000);
    if (!inp) {
      await dismissSpuriousTrustModal();
      await key('P', 'KeyP', 80, 10);
      inp = await until(`!!document.querySelector('.quick-input-widget input')`, 4000);
    }
    if (!inp) throw new Error('Paleta de comandos no se abrio');
    await sleep(250);
    await typeText(label);
    const reStr = matchRe || label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const rowOk = await until(`(() => {
      const rows = [...document.querySelectorAll('.quick-input-list .monaco-list-row')];
      return rows.some(r => new RegExp(${JSON.stringify(reStr)}, 'i').test(r.innerText));
    })()`, 2500);
    if (!rowOk) return false;
    await sleep(250);
    // Hacer clic en la primera fila que coincida para evitar ambiguedades
    const clicked = await click(`[...document.querySelectorAll('.quick-input-list .monaco-list-row')].find(r => new RegExp(${JSON.stringify(reStr)}, 'i').test(r.innerText))`, 3000);
    if (!clicked) await key('Enter', 'Enter', 13, 0, '\r');
    await sleep(400);
    return true;
  }

  async function evalInFrames(expression) {
    const out = [];
    const seenUrls = new Set();
    const tree = await cdp('Page.getFrameTree');
    const frames = [];
    const walk = (node) => {
      frames.push(node.frame);
      for (const c of node.childFrames || []) walk(c);
    };
    walk(tree.frameTree);
    for (const f of frames) {
      seenUrls.add(f.url);
      try {
        const w = await cdp('Page.createIsolatedWorld', { frameId: f.id, worldName: 'e2e' });
        const r = await cdp('Runtime.evaluate', {
          contextId: w.executionContextId,
          expression,
          awaitPromise: true,
          returnByValue: true,
        });
        out.push({ id: f.id, url: f.url, value: r.result?.value, error: r.exceptionDetails?.text });
      } catch (e) {
        out.push({ id: f.id, url: f.url, error: String(e.message || e) });
      }
    }
    // Tambien revisar targets iframe (OOPIF / webviews cross-origin)
    try {
      const targets = await (await fetch(`http://127.0.0.1:${cdpPort}/json`)).json();
      for (const t of targets) {
        if (t.type !== 'iframe' || !t.webSocketDebuggerUrl) continue;
        try {
          const val = await new Promise((resolve, reject) => {
            const tws = new WebSocket(t.webSocketDebuggerUrl);
            const timer = setTimeout(() => { try { tws.close(); } catch {} reject(new Error('timeout iframe')); }, 5000);
            tws.onopen = () => tws.send(JSON.stringify({
              id: 1,
              method: 'Runtime.evaluate',
              params: { expression, awaitPromise: true, returnByValue: true },
            }));
            tws.onmessage = (evMsg) => {
              const msg = JSON.parse(evMsg.data);
              if (msg.id === 1) {
                clearTimeout(timer);
                try { tws.close(); } catch {}
                resolve(msg.result?.result?.value);
              }
            };
            tws.onerror = (err) => { clearTimeout(timer); reject(err); };
          });
          out.push({ id: t.id, url: t.url, oopif: true, value: val });
        } catch (e) {
          out.push({ id: t.id, url: t.url, oopif: true, error: String(e.message || e) });
        }
      }
    } catch {}
    return out;
  }

  async function cleanup() {
    closed = true;
    try { ws?.close(); } catch {}
    ws = null;
    if (edge) {
      killTree(edge.pid);
      edge = null;
    }
    if (srv) {
      killTree(srv.pid);
      srv = null;
    }
    await sleep(400);
  }

  return {
    id: scenarioId,
    baseDir,
    wsDir,
    dataDir,
    edgeDir,
    note,
    notes,
    sleep,
    cdp,
    ev,
    until,
    key,
    typeText,
    click,
    clickPoint,
    snap,
    launch,
    reload,
    startServer,
    stopServer,
    trustWorkspace,
    openInExplorer,
    quickOpen,
    runCommand,
    evalInFrames,
    git: (args, cwd = wsDir, opts) => runGit(args, cwd, opts),
    getLogs: () => ({
      consoleErrors: [...new Set(consoleLogs)].slice(0, 40),
      serverStderr: serverStderr.split(/\r?\n/).filter(Boolean).slice(-60),
    }),
    get baseUrl() { return baseUrl; },
    cleanup,
  };
}
