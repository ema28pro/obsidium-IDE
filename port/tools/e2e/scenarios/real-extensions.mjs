// Extensiones reales de Open VSX: se instalan sus archivos y se comprueba que hacen su trabajo dentro de Obsidium.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { assert, E2E_DIR, installTestExtension } from '../harness.mjs';

/** Descarga una extension (la de Windows si la hay) y la deja lista en la carpeta de extensiones. */
export async function install(ctx, id) {
  const [publisher, name] = id.split('.');
  const info = await (await fetch(`https://open-vsx.org/api/${publisher}/${name}`)).json();
  const url = info.downloads?.['win32-x64'] ?? info.downloads?.universal ?? info.files?.download;
  assert(url, `Open VSX no tiene ${id}: ${info.error ?? ''}`);
  const cache = path.join(E2E_DIR, 'vsix', `${id}-${info.version}`);
  if (!fs.existsSync(path.join(cache, 'extension', 'package.json'))) {
    fs.mkdirSync(cache, { recursive: true });
    fs.writeFileSync(path.join(cache, 'a.zip'), Buffer.from(await (await fetch(url)).arrayBuffer()));
    const r = spawnSync('C:/Windows/System32/tar.exe', ['-xf', 'a.zip'], { cwd: cache, encoding: 'utf8' });
    assert(r.status === 0, `No se pudo descomprimir ${id}: ${r.stderr}`);
  }
  fs.cpSync(path.join(cache, 'extension'), path.join(ctx.dataDir, 'extensions', `${id.toLowerCase()}-${info.version}`), { recursive: true });
  ctx.note(`${id} ${info.version}`);
}

function settings(ctx, values) {
  fs.mkdirSync(path.join(ctx.dataDir, 'User'), { recursive: true });
  fs.writeFileSync(path.join(ctx.dataDir, 'User', 'settings.json'), JSON.stringify({ 'git.openRepositoryInParentFolders': 'never', 'telemetry.telemetryLevel': 'off', ...values }));
}

const write = (ctx, name, text) => {
  fs.mkdirSync(path.dirname(path.join(ctx.wsDir, name)), { recursive: true });
  fs.writeFileSync(path.join(ctx.wsDir, name), text);
};
const notices = ctx => ctx.ev(`[...document.querySelectorAll('.notification-list-item')].map(e => e.innerText.replace(/\\s+/g, ' ').trim()).join(' | ')`);
const statusBar = ctx => ctx.ev(`[...document.querySelectorAll('.statusbar-item')].map(e => e.innerText.trim()).filter(Boolean).join(' | ')`);

/** Espera a que alguno de los paneles web tenga texto que encaje, y lo devuelve. */
async function webviewText(ctx, re, timeoutMs = 30000) {
  let seen = [];
  const found = await ctx.until(async () => {
    // El contenido va en un marco dentro del marco del panel.
    seen = (await ctx.evalInFrames(`document.querySelector('.monaco-workbench') ? '' : [document, ...[...document.querySelectorAll('iframe')].map(f => { try { return f.contentDocument; } catch { return null; } })].map(d => d?.body?.innerText ?? '').join(' ').replace(/\\s+/g, ' ').trim().slice(0, 600)`)).map(f => f.value ?? f.error).filter(Boolean);
    return seen.find(t => re.test(t));
  }, timeoutMs, 700);
  assert(found, `El panel no mostro lo esperado (${re}). Paneles: ${JSON.stringify(seen)}. Titulos: ${await ctx.ev(`[...document.querySelectorAll('.tab, .pane-header, .composite.title h2, iframe.webview')].map(e => (e.getAttribute('aria-label') ?? e.innerText ?? '').slice(0, 60) || e.className).join(' | ')`)}. Avisos: ${await notices(ctx)}`);
  return found;
}

export const gitlens = {
  id: 'gitlens', lesson: 'SideX #95/#96/#83', timeoutMs: 170_000,
  title: 'GitLens: autor de cada linea, historial del archivo, comparar con la version anterior y grafico de commits',
  async run(ctx) {
    ctx.git(['init', '-b', 'main']);
    const commit = (author, message, text) => {
      write(ctx, 'suma.js', text);
      ctx.git(['add', '.']);
      ctx.git(['-c', `user.name=${author}`, '-c', 'user.email=prueba@example.com', 'commit', '-m', message]);
    };
    commit('Ana Prueba', 'primer cambio', 'const a = 1;\nconst b = 2;\n');
    commit('Beto Prueba', 'segundo cambio', 'const a = 1;\nconst b = 3;\nconsole.log(a + b);\n');
    settings(ctx, { 'gitlens.showWelcomeOnInstall': false, 'gitlens.showWhatsNewAfterUpgrades': false, 'gitlens.telemetry.enabled': false });
    await install(ctx, 'eamodio.gitlens');
    await ctx.launch();
    const bad = [], step = async (name, fn) => {
      try { await fn(); ctx.note(`bien: ${name}`); } catch (e) { bad.push(name); ctx.note(`MAL: ${name}: ${e.message}`); }
    };

    await ctx.openInExplorer('suma.js');
    await step('autor en la barra inferior', async () => {
      const line = text => `[...document.querySelectorAll('.editor-instance .view-line')].find(l => l.textContent.replace(/\\u00a0/g, ' ').includes('${text}'))`;
      await ctx.click(line('const b'), 5000);
      assert(await ctx.until(`[...document.querySelectorAll('.statusbar-item')].some(e => /Beto Prueba/.test(e.innerText))`, 25000), `Barra: ${await statusBar(ctx)}`);
      await ctx.click(line('const a'), 5000);
      assert(await ctx.until(`[...document.querySelectorAll('.statusbar-item')].some(e => /Ana Prueba/.test(e.innerText))`, 10000), `Barra: ${await statusBar(ctx)}`);
    });
    await step('autores al margen (Toggle File Blame)', async () => {
      await ctx.runCommand('GitLens: Toggle File Blame', '^GitLens: Toggle File Blame');
      assert(await ctx.until(`[...document.querySelectorAll('.editor-instance .view-line span')].some(e => /segundo|Beto/.test(getComputedStyle(e, '::before').content))`, 10000), 'No salieron las notas');
      await ctx.snap('blame.png');
      await ctx.runCommand('GitLens: Toggle File Blame', '^GitLens: Toggle File Blame');
    });
    await step('comparar con la version anterior', async () => {
      await ctx.runCommand('GitLens: Open Changes with Previous Revision', 'Open Changes with Previous Revision');
      assert(await ctx.until(`/const.b.=.2/.test(document.querySelector('.monaco-diff-editor .editor.original .view-lines')?.textContent ?? '')`, 12000), `Pestanas: ${await ctx.ev(`[...document.querySelectorAll('.tab')].map(e => e.innerText).join(', ')`)}`);
    });
    await step('historial del archivo', async () => {
      await ctx.runCommand('GitLens: Show File History View', 'Show File History');
      assert(await ctx.until(`['primer cambio', 'segundo cambio'].every(t => [...document.querySelectorAll('.monaco-list-row')].some(r => r.innerText.includes(t)))`, 20000), `Filas: ${await ctx.ev(`[...document.querySelectorAll('.pane-body .monaco-list-row')].map(r => r.innerText.replace(/\\s+/g, ' ')).slice(0, 20).join(' | ')`)}`);
    });
    await step('grafico de commits', async () => {
      await ctx.runCommand('GitLens: Show Commit Graph', 'Show Commit Graph');
      ctx.note(`grafico: ${(await webviewText(ctx, /\w{4}/, 25000)).slice(0, 200)}`);
    });
    ctx.note(`avisos: ${await notices(ctx)}`);
    assert(!bad.length, `Fallo: ${bad.join('; ')}`);
  },
};

export const rainbowCsv = {
  id: 'rainbow-csv', lesson: 'SideX #121', timeoutMs: 90_000, title: 'Rainbow CSV pinta cada columna de un color',
  async run(ctx) {
    write(ctx, 'datos.csv', 'nombre,edad,ciudad\nAna,30,Lima\nBeto,41,Quito\n');
    await install(ctx, 'mechatroner.rainbow-csv');
    settings(ctx, {});
    await ctx.launch();
    await ctx.openInExplorer('datos.csv');
    const colors = `new Set([...document.querySelectorAll('.editor-instance .view-line')].find(l => /Ana/.test(l.textContent)) ? [...[...document.querySelectorAll('.editor-instance .view-line')].find(l => /Ana/.test(l.textContent)).querySelectorAll('span span')].map(s => getComputedStyle(s).color) : []).size`;
    assert(await ctx.until(`${colors} >= 3`, 20000), `Colores distintos: ${await ctx.ev(colors)}`);
  },
};

export const materialIcons = {
  id: 'material-icons', lesson: 'SideX #119, RSCode #859', timeoutMs: 90_000, title: 'Material Icon Theme pinta los iconos del explorador',
  async run(ctx) {
    write(ctx, 'app.js', '1;\n');
    await install(ctx, 'PKief.material-icon-theme');
    settings(ctx, { 'workbench.iconTheme': 'material-icon-theme' });
    await ctx.launch();
    const icon = `[...document.querySelectorAll('.explorer-folders-view .monaco-icon-label')].filter(e => /app\\.js/.test(e.textContent)).map(e => getComputedStyle(e, '::before').backgroundImage).find(b => b.includes('url('))`;
    const image = await ctx.until(icon, 20000);
    assert(image, 'El archivo no tiene icono');
    const loaded = await ctx.ev(`new Promise(done => { const i = new Image(); i.onload = () => done(i.naturalWidth > 0); i.onerror = () => done(false); i.src = ${JSON.stringify(image)}.match(/url\\("?(.*?)"?\\)/)[1]; })`);
    assert(loaded, `La imagen no carga: ${image}`);
  },
};

export const prettier = {
  id: 'prettier', lesson: 'SideX #95', timeoutMs: 90_000, title: 'Prettier da formato al documento',
  async run(ctx) {
    write(ctx, 'feo.js', 'const a={b:1,c:[1,2]}\n');
    await install(ctx, 'esbenp.prettier-vscode');
    settings(ctx, { 'editor.defaultFormatter': 'esbenp.prettier-vscode', 'editor.formatOnSave': true });
    await ctx.launch();
    await ctx.openInExplorer('feo.js');
    await ctx.sleep(3000);
    await ctx.runCommand('Format Document', '^Format Document(?! With)');
    await ctx.sleep(3000);
    await ctx.key('s', 'KeyS', 83, 2);
    const read = () => fs.readFileSync(path.join(ctx.wsDir, 'feo.js'), 'utf8');
    assert(await ctx.until(() => read().includes('const a = { b: 1, c: [1, 2] };'), 12000), `Quedo: ${read()}. Avisos: ${await notices(ctx)}`);
  },
};

export const eslint = {
  id: 'eslint', lesson: 'SideX #95', timeoutMs: 150_000, title: 'ESLint marca un error',
  async run(ctx) {
    write(ctx, 'package.json', '{"name":"p","version":"1.0.0"}');
    write(ctx, 'eslint.config.js', 'module.exports = [{ rules: { "no-undef": "error" } }];');
    write(ctx, 'mal.js', 'noExiste();\n');
    const r = spawnSync('npm install eslint@9 --no-audit --no-fund', { cwd: ctx.wsDir, encoding: 'utf8', shell: true });
    assert(r.status === 0, `npm: ${r.stderr}`);
    await install(ctx, 'dbaeumer.vscode-eslint');
    settings(ctx, {});
    await ctx.launch();
    await ctx.openInExplorer('mal.js');
    assert(await ctx.until(`!!document.querySelector('.editor-instance .squiggly-error')`, 40000), `Sin subrayado. Barra: ${await statusBar(ctx)}. Avisos: ${await notices(ctx)}`);
  },
};

export const python = {
  id: 'python', lesson: 'RSCode #1178/#1198', timeoutMs: 200_000, title: 'Python encuentra el interprete',
  async run(ctx) {
    write(ctx, 'hola.py', 'print("hola")\n');
    await install(ctx, 'ms-python.python');
    settings(ctx, {});
    await ctx.launch();
    await ctx.openInExplorer('hola.py');
    assert(await ctx.until(`[...document.querySelectorAll('.statusbar-item')].some(e => /\\b3\\.\\d+/.test(e.innerText))`, 60000), `Barra: ${await statusBar(ctx)}. Avisos: ${await notices(ctx)}`);
    ctx.note(`barra: ${await statusBar(ctx)}`);
  },
};

export const yaml = {
  id: 'yaml', lesson: 'SideX #95', timeoutMs: 90_000, title: 'YAML marca un archivo mal escrito',
  async run(ctx) {
    write(ctx, 'mal.yaml', 'a: 1\nb: [1, 2\nc: 3\n');
    await install(ctx, 'redhat.vscode-yaml');
    settings(ctx, { 'redhat.telemetry.enabled': false });
    await ctx.launch();
    await ctx.openInExplorer('mal.yaml');
    assert(await ctx.until(`!!document.querySelector('.editor-instance .squiggly-error')`, 40000), `Sin subrayado. Avisos: ${await notices(ctx)}`);
  },
};

/** Paneles de IA: sin cuenta solo se puede ver que cargan y enseñan su pantalla de entrada. */
const aiPanel = (id, extension, command, match, text) => ({
  id, lesson: 'RSCode #1432/#626/#572/#1335', timeoutMs: 200_000, title: `${extension}: su panel se dibuja`,
  async run(ctx) {
    write(ctx, 'a.txt', 'hola\n');
    await install(ctx, extension);
    settings(ctx, {});
    await ctx.launch();
    await ctx.sleep(4000);
    await ctx.runCommand(command, match);
    ctx.note(`panel: ${(await webviewText(ctx, text, 45000)).slice(0, 300)}`);
    ctx.note(`avisos: ${await notices(ctx)}`);
  },
});
export const claudePanel = aiPanel('claude-panel', 'Anthropic.claude-code', 'Claude Code: Open in New Tab', 'Claude Code: Open in New Tab', /claude|sign|log ?in/i);
export const codexPanel = aiPanel('codex-panel', 'openai.chatgpt', 'Codex: Open Codex Sidebar', 'Open Codex Sidebar', /codex|chatgpt|sign/i);
export const geminiPanel = aiPanel('gemini-panel', 'google.geminicodeassist', 'View: Show Gemini Code Assist', 'Gemini Code Assist', /gemini|sign|google/i);

export const terminalSuggest = {
  id: 'terminal-suggest', lesson: 'Las listas de sugerencias se cargan al usarlas, y sin la integracion del terminal no salen', timeoutMs: 150_000, title: 'El terminal sugiere los subcomandos de git',
  async run(ctx) {
    ctx.git(['init', '-b', 'main']);
    settings(ctx, { 'terminal.integrated.suggest.enabled': true, 'terminal.integrated.defaultProfile.windows': 'PowerShell' });
    await ctx.launch();
    await ctx.runCommand('Terminal: Create New Terminal', '^Terminal: Create New Terminal');
    assert(await ctx.until(`!!document.querySelector('.terminal-wrapper .xterm')`, 10000), 'No se abrio el terminal');
    await ctx.sleep(8000);
    for (const c of 'git che') { await ctx.key(c, c === ' ' ? 'Space' : `Key${c.toUpperCase()}`, c === ' ' ? 32 : c.toUpperCase().charCodeAt(0), 0, c); await ctx.sleep(120); }
    const rows = `[...document.querySelectorAll('.workbench-suggest-widget .monaco-list-row')].map(r => r.innerText.replace(/\\s+/g, ' ').trim())`;
    let seen = await ctx.until(`(r => r.some(t => /checkout/.test(t)) && r)(${rows})`, 6000);
    if (!seen) {
      // La primera vez se pide a PowerShell la lista de todos sus comandos, y con muchos modulos tarda.
      const start = Date.now();
      await ctx.key(' ', 'Space', 32, 2);
      seen = await ctx.until(`(r => r.some(t => /checkout/.test(t)) && r)(${rows})`, 80000, 300);
      ctx.note(`con Ctrl+Espacio: ${Math.round((Date.now() - start) / 1000)} s; ${await ctx.ev(`document.querySelector('.workbench-suggest-widget')?.innerText.slice(0, 80)`)}`);
    }
    assert(seen, `Sin sugerencias: ${JSON.stringify(await ctx.ev(rows))}`);
    ctx.note(`sugerencias: ${JSON.stringify(seen.slice(0, 5))}`);
  },
};

export const terminalFlood = {
  id: 'terminal-flood', lesson: 'RSCode #762, Zed #50883, Terax #443', timeoutMs: 200_000, title: 'Con mucha salida en el terminal la ventana sigue respondiendo',
  async run(ctx) {
    settings(ctx, { 'terminal.integrated.defaultProfile.windows': 'Command Prompt' });
    write(ctx, 'mucho.txt', Array.from({ length: 300_000 }, (_, i) => `linea ${i} ${'x'.repeat(60)}`).join('\r\n') + '\r\n');
    await ctx.launch();
    await ctx.runCommand('Terminal: Create New Terminal', '^Terminal: Create New Terminal');
    assert(await ctx.until(`!!document.querySelector('.terminal-wrapper .xterm')`, 10000), 'No se abrio el terminal');
    await ctx.sleep(3000);
    await ctx.typeText('type mucho.txt & echo hecho> fin.txt');
    await ctx.key('Enter', 'Enter', 13, 0, '\r');
    const start = Date.now();
    let worst = 0;
    const done = await ctx.until(async () => {
      const t = Date.now();
      await ctx.ev(`new Promise(r => requestAnimationFrame(r))`);
      worst = Math.max(worst, Date.now() - t);
      return fs.existsSync(path.join(ctx.wsDir, 'fin.txt'));
    }, 60000, 50);
    ctx.note(`300.000 lineas en ${((Date.now() - start) / 1000).toFixed(1)} s; peor pausa ${worst} ms`);
    assert(done, 'La salida no termino en 60 s');
    assert(worst < 2000, `La ventana se paro ${worst} ms`);
  },
};

export const untrustedFolder = {
  id: 'untrusted-folder', lesson: 'RSCode #1347/#1367/#1304', timeoutMs: 90_000, title: 'Una carpeta sin confianza no ejecuta extensiones que la piden, y al confiar si',
  async run(ctx) {
    const mark = path.join(ctx.baseDir, 'activada.txt');
    installTestExtension(ctx, 'pide-confianza', `exports.activate = () => require('fs').writeFileSync(${JSON.stringify(mark)}, 'si');`,
      { main: './extension.js', extensionKind: ['workspace'], capabilities: { untrustedWorkspaces: { supported: false, description: 'x' } } });
    settings(ctx, { 'security.workspace.trust.startupPrompt': 'never' });
    await ctx.launch({ trust: false });
    await ctx.sleep(12000);
    assert(!fs.existsSync(mark), 'Se ejecuto sin confianza');
    assert(await ctx.trustWorkspace(), 'No se pudo confiar en la carpeta');
    assert(await ctx.until(() => fs.existsSync(mark), 20000), 'Al confiar no se activo');
  },
};

export const realExtensionScenarios = [gitlens, rainbowCsv, materialIcons, prettier, eslint, python, yaml, claudePanel, codexPanel, geminiPanel, terminalSuggest, terminalFlood, untrustedFolder];
