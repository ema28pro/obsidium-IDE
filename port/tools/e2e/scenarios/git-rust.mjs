// Las lecturas de Git las responde el servidor. Si fallara, la extension volveria a `git.exe` sin que se notase.
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';

export const gitReadsInRust = {
  id: 'git-rust',
  lesson: 'Peticion del usuario: pasar la extension de Git a Rust',
  title: 'Cambios, ramas y archivos de Git se leen sin arrancar git.exe',
  async run(ctx) {
    ctx.git(['init', '-b', 'main']);
    ctx.git(['config', 'user.name', 'Test']);
    ctx.git(['config', 'user.email', 'test@example.com']);
    const file = path.join(ctx.wsDir, 'demo.txt');
    fs.writeFileSync(file, 'linea original\n');
    ctx.git(['add', '.']);
    ctx.git(['commit', '-m', 'init']);
    ctx.git(['branch', 'otra']);
    fs.writeFileSync(file, 'linea cambiada\n');
    await ctx.launch();

    const branch = name => ctx.until(`[...document.querySelectorAll('.statusbar-item')].some(e => e.innerText.trim().startsWith('${name}'))`, 20000);
    assert(await branch('main'), 'No salio la rama en la barra de estado');
    assert(await ctx.click(`document.querySelector('.activitybar a.action-label[aria-label*="Source Control"]')`, 8000), 'No se pudo abrir Source Control');
    assert(await ctx.click(`[...document.querySelectorAll('.scm-view .monaco-list-row')].find(r => /demo\\.txt/.test(r.innerText))`, 12000), 'demo.txt no salio en los cambios');
    assert(await ctx.until(`/linea\\s+original/.test(document.querySelector('.monaco-diff-editor .editor.original .view-lines')?.textContent ?? '')`, 12000), 'La comparacion no enseño la version del commit');
    ctx.git(['switch', 'otra']);
    assert(await branch('otra'), `La barra de estado no siguio el cambio de rama: ${await ctx.ev(`[...document.querySelectorAll('.statusbar-item')].map(e => e.innerText.trim()).filter(Boolean).join(' | ') + ' foco=' + document.hasFocus()`)}; HEAD=${fs.readFileSync(path.join(ctx.wsDir, '.git/HEAD'), 'utf8').trim()}`);
    await ctx.snap('shot.png');

    const log = fs.readFileSync(path.join(ctx.dataDir, 'logs/exthost/vscode.git/Git.log'), 'utf8');
    const run = [...log.matchAll(/> git (.*?) \[\d+ms\]/g)].map(match => match[1]);
    assert(run.some(command => command.startsWith('rev-parse')), 'El registro de Git no dice que comandos se ejecutaron');
    const spare = run.filter(command => /^(status|check-ignore|for-each-ref|show --textconv|ls-files --stage|ls-tree|cat-file|merge-base|config --get commit\.template|.*log .*--stdin)/.test(command));
    assert(!spare.length, `Se siguio arrancando git.exe para leer: ${JSON.stringify(spare)}`);
    ctx.note(`git.exe: ${run.length} veces`);
  },
};
