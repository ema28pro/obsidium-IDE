// Copilot solo con autocompletado: su extension arranca sin que se cargue el chat.
import fs from 'node:fs';
import path from 'node:path';
import { assert, assertEq } from '../harness.mjs';

// Apunta cada medio segundo si Copilot esta y si ya arranco. Un archivo por proceso: al recargar, el viejo sigue vivo unos segundos.
const ESPIA = `const v = require('vscode'), fs = require('node:fs'), path = require('node:path');
exports.activate = () => {
  const f = path.join(__dirname, 'estado-' + Date.now() + '.txt');
  const mira = () => { const c = v.extensions.getExtension('GitHub.copilot-chat'); fs.writeFileSync(f, c ? (c.isActive ? 'activo' : 'arrancando') : 'no esta'); };
  mira(); setInterval(mira, 500);
};
`;

export const copilotCompletionsOnly = {
  id: 'copilot-completions-only',
  lesson: 'Copilot iba entero o nada: no se podia tener el autocompletado sin el chat',
  title: 'Con "Suggestions Only", Copilot arranca sin el chat, ofrece iniciar sesion y se puede apagar',
  async run(ctx) {
    const dir = path.join(ctx.dataDir, 'extensions', 'obsidium-e2e.mira-0.0.1');
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({
      name: 'mira', publisher: 'obsidium-e2e', version: '0.0.1', engines: { vscode: '*' },
      main: './extension.js', extensionKind: ['workspace'], activationEvents: ['onStartupFinished'],
      capabilities: { untrustedWorkspaces: { supported: true } },
    }));
    fs.writeFileSync(path.join(dir, 'extension.js'), ESPIA);
    const estados = () => fs.readdirSync(dir).filter(f => f.startsWith('estado-')).sort();
    let anteriores = 0;
    const estado = () => { const f = estados().slice(anteriores).at(-1); return f ? fs.readFileSync(path.join(dir, f), 'utf8') : 'sin proceso de extensiones'; };

    const FILAS = `[...document.querySelectorAll('.quick-input-widget .monaco-list-row')].map(e => e.querySelector('.label-name')?.textContent.trim())`;
    const paleta = async texto => {
      await ctx.key('F1', 'F1', 112, 0);
      await ctx.until(`document.activeElement?.closest('.quick-input-widget') != null`, 3000, 50);
      await ctx.typeText(texto);
      await ctx.until(`(${FILAS})[0]?.includes(${JSON.stringify(texto.split(' ').slice(-2).join(' '))}) ?? false`, 5000, 100);
      return ctx.ev(FILAS);
    };
    const elegir = async opcion => {
      const filas = await paleta('Choose Copilot Mode');
      assert(filas[0]?.includes('Choose Copilot Mode'), `La paleta no ofrece los modos: ${JSON.stringify(filas)}`);
      await ctx.key('Enter', 'Enter', 13, 0);
      const fila = `[...document.querySelectorAll('.quick-input-widget .monaco-list-row')].find(e => e.querySelector('.label-name')?.textContent.trim() === '${opcion}')`;
      assert(await ctx.until(`!!(${fila})`, 5000), `No sale ${opcion}`);
      await ctx.snap('modos.png');
      const opciones = await ctx.ev(FILAS);
      await ctx.click(fila, 3000);
      return opciones;
    };

    await ctx.launch({ trust: true });
    await elegir('Suggestions Only');
    assert(await ctx.until(`[...document.querySelectorAll('.notification-toast')].some(e => e.textContent.includes('Reload the window'))`, 8000), 'No salio el aviso de recargar');
    await ctx.sleep(500);
    anteriores = estados().length;
    await ctx.reload();
    assertEq(await ctx.ev('globalThis.__OBSIDIUM_CHAT_ENABLED__'), false, 'chat cargado');
    assert(await ctx.until(() => estado() === 'activo', 28000, 250), `Copilot no arranco sin el chat: ${estado()}`);
    const barra = `document.querySelector('.part.statusbar').textContent.includes('Sign In')`;
    assert(await ctx.until(barra, 5000), 'La barra no ofrece iniciar sesion');
    const iconos = await ctx.ev(`[...document.querySelectorAll('.part.activitybar .action-label')].map(e => e.getAttribute('aria-label') ?? '')`);
    assert(iconos.length > 3 && !iconos.some(i => /chat/i.test(i)), `Queda un icono de chat: ${JSON.stringify(iconos)}`);
    // Este comando solo sale si Copilot tiene permiso para dar sugerencias.
    const menu = await paleta('Copilot Open Status Menu');
    assert(menu.some(f => /Open Status Menu/.test(f)), `Copilot no tiene activas las sugerencias: ${JSON.stringify(menu)}`);
    await ctx.key('Escape', 'Escape', 27, 0);
    await ctx.snap('shot.png');

    const opciones = await elegir('Off');
    assert(opciones.includes('Sign In to GitHub'), `Sin opcion de iniciar sesion: ${JSON.stringify(opciones)}`);
    assert(await ctx.until(() => estado() === 'no esta', 15000, 250), `Copilot sigue tras apagarlo: ${estado()}`);
    assertEq(await ctx.ev(barra), false, 'icono de Copilot en la barra con Copilot apagado');
    ctx.note(JSON.stringify(ctx.getLogs().consoleErrors.filter(x => /NOT registered|not a function|Unknown actor|copilot|Chat no/i.test(x)).map(x => x.replace(/\s+/g, ' ').slice(0, 220))));
  },
};

// Hace de GitHub dentro del motor de extensiones: da un permiso de cuenta gratuita y una sugerencia inventados. Nada sale del equipo.
const GITHUB_FALSO = `const v = require('vscode'), fs = require('node:fs'), path = require('node:path');
const log = t => fs.appendFileSync(path.join(__dirname, 'red.txt'), t + '\\n');
const json = (o, s = 200) => new Response(JSON.stringify(o), { status: s, headers: { 'content-type': 'application/json' } });
const exp = Math.floor(Date.now() / 1000) + 3600;
const falso = async input => {
  const url = String(input?.url ?? input);
  log(url);
  if (/nltoken/.test(url)) return json({ token: 'tid=prueba;exp=' + exp + ';sku=free_limited_copilot:mac', expires_at: exp, refresh_in: 3000, sku: 'free_limited_copilot', individual: true, blackbird_clientside_indexing: false, code_quote_enabled: false, code_review_enabled: false, codesearch: false, copilotignore_enabled: false, public_suggestions: 'enabled', telemetry: 'disabled', endpoints: { api: 'https://api.individual.githubcopilot.com', proxy: 'https://proxy.individual.githubcopilot.com', telemetry: 'https://telemetry.individual.githubcopilot.com' } });
  if (/engines\\/.*completions/.test(url)) return new Response('data: ' + JSON.stringify({ id: 'p', created: 1, model: 'p', choices: [{ text: 'SUGERENCIA_DE_COPILOT', index: 0, finish_reason: 'stop' }] }) + '\\n\\ndata: [DONE]\\n\\n', { status: 200, headers: { 'content-type': 'text/event-stream' } });
  return json({ data: [] }, 404);
};
globalThis.fetch = falso;
globalThis.__vscodePatchedFetch = falso;
globalThis.__vscodeCreateFetchPatch = () => falso;
for (const m of ['node:https', 'node:http']) {
  const h = require(m), real = h.request;
  h.request = (...a) => { const t = String(a[0]?.hostname ?? a[0]?.host ?? a[0]); if (/github/.test(t)) { log('bloqueado ' + t); throw new Error('sin red en la prueba'); } return real(...a); };
}
exports.activate = () => v.workspace.getConfiguration().update('obsidium.copilot.mode', 'completionsOnly', true);
`;

export const copilotSuggestion = {
  id: 'copilot-suggestion',
  lesson: 'Copilot solo da sugerencias con un ajuste que define el chat: sin cargarlo no salia ninguna',
  title: 'Sin el chat cargado, Copilot pinta una sugerencia al escribir (GitHub simulado)',
  async run(ctx) {
    const dir = path.join(ctx.dataDir, 'extensions', 'obsidium-e2e.github-falso-0.0.1');
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({
      name: 'github-falso', publisher: 'obsidium-e2e', version: '0.0.1', engines: { vscode: '*' },
      main: './extension.js', extensionKind: ['workspace'], activationEvents: ['*'],
      capabilities: { untrustedWorkspaces: { supported: true } },
    }));
    fs.writeFileSync(path.join(dir, 'extension.js'), GITHUB_FALSO);
    fs.writeFileSync(path.join(ctx.wsDir, 'a.js'), 'const uno = 1;\n');
    fs.mkdirSync(path.join(ctx.dataDir, 'Machine'), { recursive: true });
    fs.writeFileSync(path.join(ctx.dataDir, 'Machine', 'settings.json'), JSON.stringify({
      'chat.allowAnonymousAccess': true,
      'github.copilot.advanced.debug.useNodeFetchFetcher': true,
      'github.copilot.chat.debug.useNodeFetchFetcher': true,
      'telemetry.telemetryLevel': 'off',
    }));
    await ctx.launch({ trust: true });
    // Al confiar en la carpeta la ventana se recarga: si el modo ya estaba guardado, arranca sin chat y no hay aviso.
    const aviso = `[...document.querySelectorAll('.notification-toast')].some(e => e.textContent.includes('Reload the window'))`;
    assert(await ctx.until(`globalThis.__OBSIDIUM_CHAT_ENABLED__ === false || ${aviso}`, 15000), 'No salio el aviso de recargar');
    if (await ctx.ev('globalThis.__OBSIDIUM_CHAT_ENABLED__') !== false) {
      await ctx.sleep(500);
      await ctx.reload();
    }
    assertEq(await ctx.ev('globalThis.__OBSIDIUM_CHAT_ENABLED__'), false, 'chat cargado');
    const red = () => { try { return fs.readFileSync(path.join(dir, 'red.txt'), 'utf8').trim().split('\n'); } catch { return []; } };
    const conCuenta = await ctx.until(`!!document.querySelector('.part.statusbar .codicon-copilot') && !document.querySelector('.part.statusbar').textContent.includes('Sign In')`, 20000);
    assert(conCuenta, `Copilot no consiguio permiso: ${JSON.stringify(red().slice(-8))}`);
    await ctx.key('p', 'KeyP', 80, 2);
    await ctx.sleep(500);
    await ctx.typeText('a.js');
    await ctx.sleep(1000);
    await ctx.key('Enter', 'Enter', 13, 0);
    assert(await ctx.click(`document.querySelector('.editor-instance .view-line')`, 8000), 'No se abrio a.js');
    await ctx.key('End', 'End', 35, 2);
    await ctx.typeText('const dos = ');
    // Copilot puede tardar unos segundos en estar listo: se sigue escribiendo, como haria una persona.
    let sale = false;
    let intentos = 0;
    for (; !sale && intentos < 6; intentos++) {
      if (intentos) await ctx.typeText('1 + ');
      sale = await ctx.until(`document.querySelector('.editor-instance .view-lines')?.textContent.includes('SUGERENCIA_DE_COPILOT') ?? false`, 2500);
    }
    ctx.note(`sugerencia al intento ${intentos}`);
    await ctx.snap('shot.png');
    assert(sale, `No salio la sugerencia: ${JSON.stringify([...new Set(red())].slice(-10))}`);
  },
};

export const copilotModeEntries = {
  id: 'copilot-mode-entries',
  lesson: 'Con el chat activo, los modos de Copilot solo se encontraban en la paleta de comandos',
  title: 'Los modos de Copilot se abren desde su icono de la barra inferior y desde su engranaje',
  async run(ctx) {
    await ctx.launch({ trust: true });
    const modos = `[...document.querySelectorAll('.quick-input-widget .monaco-list-row')].some(e => e.textContent.includes('Suggestions Only'))`;
    const icono = `document.querySelector('.part.statusbar .codicon-copilot')`;
    assert(await ctx.until(`!!${icono}`, 15000), 'No esta el icono de Copilot');
    const [x, y] = await ctx.ev(`(() => { const b = ${icono}.getBoundingClientRect(); return [b.x + b.width / 2, b.y + b.height / 2]; })()`);
    const linea = `document.querySelector('.obsidium-copilot-mode')`;
    await ctx.cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x: x - 60, y: y - 200 });
    await ctx.cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
    const sale = await ctx.until(`!!${linea}`, 5000);
    await ctx.sleep(400);
    await ctx.snap('icono.png');
    assert(sale, 'El panel del icono no ofrece los modos');
    assert(await ctx.click(linea, 3000), 'No se puede pulsar la linea de modos');
    assert(await ctx.until(modos, 5000), 'El icono no abre los modos');
    await ctx.key('Escape', 'Escape', 27, 0);

    await ctx.key('X', 'KeyX', 88, 10);
    assert(await ctx.click(`document.querySelector('.extensions-viewlet .monaco-editor')`, 8000), 'No se abrio el panel de extensiones');
    await ctx.key('a', 'KeyA', 65, 2);
    await ctx.typeText('@builtin copilot');
    const fila = `[...document.querySelectorAll('.extensions-viewlet .extension-list-item')].find(e => /Copilot/.test(e.querySelector('.name')?.textContent ?? ''))`;
    assert(await ctx.until(`!!(${fila})`, 8000), 'Copilot no sale en el panel');
    await ctx.sleep(500);
    const item = `[...document.querySelectorAll('.shadow-root-host')].flatMap(h => [...(h.shadowRoot?.querySelectorAll('.action-item') ?? [])]).concat([...document.querySelectorAll('.monaco-menu .action-item')]).find(e => /Choose Copilot Mode/.test(e.textContent))`;
    // La lista se redibuja al llegar los datos y puede cerrar el menu: se vuelve a pulsar.
    let enMenu = false;
    for (let n = 0; n < 3 && !enMenu; n++) {
      assert(await ctx.click(`(${fila}).querySelector('.codicon-extensions-manage')`, 5000), 'Copilot no tiene engranaje');
      enMenu = await ctx.until(`!!(${item})`, 2500);
    }
    await ctx.sleep(300);
    await ctx.snap('engranaje.png');
    assert(enMenu, 'El engranaje no ofrece los modos');
    await ctx.click(item, 3000);
    assert(await ctx.until(modos, 5000), 'El engranaje no abre los modos');
    await ctx.snap('shot.png');
  },
};
