// Capturas del README al doble de resolucion, con un perfil vacio y una copia de este proyecto. No toca el Obsidium del usuario.
// Uso: OBSIDIUM_ROOT=<carpeta con out-workbench, out-exthost y target/debug> bun port/tools/readme/capturas.mjs [inicio]
import fs from 'node:fs';
import path from 'node:path';
import { WORKTREE, createScenarioContext, sleep } from '../e2e/harness.mjs';

// La portada va en una ventana mas pequena: en grande y sin nada abierto se ve vacia.
const inicio = process.argv[2] === 'inicio';
const ctx = createScenarioContext('capturas', { edgeArgs: ['--force-device-scale-factor=2', `--window-size=${inicio ? '980,720' : '1440,980'}`] });
const folder = path.join(ctx.baseDir, 'obsidium');
const out = path.join(WORKTREE, 'docs/readme');
const git = (...args) => ctx.git(['-c', 'user.name=Obsidium', '-c', 'user.email=obsidium@example.invalid', ...args], folder);

async function shot(name) {
  await ctx.cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 900, y: 5 });
  await ctx.ev(`document.querySelectorAll('.notifications-toasts').forEach(e => e.style.display = 'none')`);
  await sleep(1200);
  const { data } = await ctx.cdp('Page.captureScreenshot', { format: 'webp', quality: 92 });
  fs.writeFileSync(path.join(out, name), Buffer.from(data, 'base64'));
  ctx.note(name);
}

try {
  for (const item of ['crates/workbench-server', 'crates/rscode-files', 'crates/rscode-search', 'docs/PLAN.md', 'Cargo.toml', 'package.json', 'README.md', 'LICENSE']) {
    fs.cpSync(path.join(WORKTREE, item), path.join(folder, item), { recursive: true });
  }
  git('init', '-q', '-b', 'main'); git('add', '-A'); git('commit', '-qm', 'Obsidium');
  fs.appendFileSync(path.join(folder, 'docs/PLAN.md'), '\nCambio de ejemplo.\n');
  await ctx.launch({ folderArg: folder });
  if (await ctx.ev(`!!document.querySelector('.part.auxiliarybar')?.offsetWidth`)) await ctx.runCommand('View: Toggle Secondary Side Bar Visibility');
  if (inicio) {
    await ctx.runCommand('View: Toggle Primary Side Bar Visibility');
    await shot('inicio.webp');
    await ctx.cleanup();
    process.exit();
  }
  await ctx.runCommand('Preferences: Toggle between Light/Dark Themes');

  await ctx.quickOpen('channel.rs');
  await ctx.quickOpen('protocol.rs');
  // Git cambia el entorno al arrancar: un terminal abierto antes sale con un aviso.
  await sleep(5000);
  await ctx.runCommand('Terminal: Create New Terminal');
  await ctx.until(`!!document.querySelector('.terminal-wrapper .xterm-screen')`, 20000);
  await sleep(8000);
  await ctx.typeText("function prompt { 'PS obsidium> ' }; cls");
  await ctx.key('Enter', 'Enter', 13, 0, '\r');
  await sleep(2500);
  await ctx.typeText('git status; git log --oneline --decorate');
  await ctx.key('Enter', 'Enter', 13, 0, '\r');
  await sleep(4000);
  await shot('editor.webp');

  await ctx.runCommand('View: Close Panel', 'Close Panel|Hide Panel').catch(() => ctx.runCommand('View: Toggle Panel Visibility'));
  await ctx.runCommand('View: Show Extensions', 'Show Extensions');
  await ctx.until(`!!document.querySelector('.extensions-viewlet input, .extensions-viewlet .monaco-editor')`, 10000);
  await sleep(500);
  await ctx.typeText('python');
  await ctx.until(`document.querySelectorAll('.extensions-viewlet .extension-list-item .name').length > 4`, 20000);
  await sleep(2500);
  await ctx.click(`document.querySelector('.extensions-viewlet .extension-list-item')`);
  await ctx.until(`!!document.querySelector('.extension-editor .name')?.textContent`, 15000);
  await sleep(5000);
  await shot('extensiones.webp');
} catch (error) {
  await ctx.snap('fallo.png').catch(() => {});
  console.error(error);
  process.exitCode = 1;
} finally {
  await ctx.cleanup();
}
process.exit();
