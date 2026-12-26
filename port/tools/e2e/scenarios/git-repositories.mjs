// Lista de repositorios del panel de Git: se ve sola, con la rama pulsable y los worktrees, y se puede quitar uno.
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';

export const gitRepositories = {
  id: 'git-repositories',
  lesson: 'Peticion del usuario: varios repositorios, rama y worktrees en Source Control',
  title: 'Los repositorios, sus ramas y sus worktrees se ven y se manejan desde el panel de Git',
  async run(ctx) {
    for (const name of ['repo-uno', 'repo-dos']) {
      const dir = path.join(ctx.wsDir, name);
      fs.mkdirSync(dir);
      fs.writeFileSync(path.join(dir, 'a.txt'), 'a\n');
      ctx.git(['init', '-b', 'main', name]);
      ctx.git(['-C', name, 'add', '.']);
      ctx.git(['-C', name, '-c', 'user.name=Test', '-c', 'user.email=test@example.com', 'commit', '-m', 'init']);
    }
    ctx.git(['-C', 'repo-uno', 'branch', 'otra']);
    // Fuera de la carpeta abierta: solo aparece si se buscan los worktrees.
    ctx.git(['-C', 'repo-uno', 'worktree', 'add', '-b', 'arreglo', '../../arbol-arreglo']);
    await ctx.launch();

    const rowsExpr = `[...document.querySelectorAll('.scm-repositories-view .monaco-list-row')]`;
    const rows = () => ctx.ev(`${rowsExpr}.map(r => r.innerText.replace(/\\s+/g, ' ').trim())`);
    const row = name => `${rowsExpr}.find(r => r.innerText.includes('${name}'))`;
    const openScm = () => ctx.click(`document.querySelector('.activitybar a.action-label[aria-label*="Source Control"]')`, 8000);
    const menuItem = text => `[...document.querySelectorAll('.monaco-menu .action-item')].find(e => e.innerText.trim().startsWith('${text}'))`;

    assert(await openScm(), 'No se pudo abrir Source Control');
    const all = await ctx.until(async () => { const r = await rows(); return r.length === 3 && r.every(t => /main|arreglo/.test(t)) && r; }, 20000);
    await ctx.snap('lista.png');
    assert(all, `Se esperaban dos repositorios y un worktree con su rama: ${JSON.stringify(await rows())}`);
    ctx.note(`filas: ${JSON.stringify(all)}`);
    assert(await ctx.ev(`!!document.querySelector('[aria-label^="Open Another Repository"]')`), 'Falta el boton para abrir otro repositorio');

    // Pulsar la rama permite cambiarla.
    assert(await ctx.click(`[...(${row('repo-uno')}).querySelectorAll('.action-label')].find(e => /main/.test(e.innerText))`), 'No se pudo pulsar la rama');
    assert(await ctx.click(`[...document.querySelectorAll('.quick-input-list .monaco-list-row')].find(r => r.innerText.trim().startsWith("otra"))`), 'La lista de ramas no ofrece "otra"');
    assert(await ctx.until(() => ctx.git(['-C', 'repo-uno', 'branch', '--show-current']).stdout.trim() === 'otra', 10000), 'La rama no cambio en Git');
    assert(await ctx.until(`/otra/.test((${row('repo-uno')})?.innerText)`, 8000), 'La lista no muestra la rama nueva');

    // Quitar un repositorio de la lista no borra nada del disco.
    // Mientras Git termina el cambio de rama, la opcion sale en gris: se vuelve a abrir el menu.
    const ready = await ctx.until(async () => {
      await ctx.click(row('repo-dos'), 3000, { button: 'right' });
      if (await ctx.until(`(() => { const e = ${menuItem('Close Repository')}; return !!e && !e.classList.contains('disabled') && !e.querySelector('.disabled'); })()`, 700)) return true;
      await ctx.key('Escape', 'Escape', 27);
      return false;
    }, 12000);
    await ctx.sleep(500);
    assert(ready && await ctx.click(menuItem('Close Repository'), 3000), 'No se pudo cerrar repo-dos');
    assert(await ctx.until(`!(${row('repo-dos')})`, 8000), 'repo-dos sigue en la lista');
    await ctx.sleep(1000);
    assert(await ctx.ev(`!!(${row('repo-uno')}) && !!(${row('arbol-arreglo')})`), `Al cerrar uno se cerraron otros: ${JSON.stringify(await rows())}`);
    assert(fs.existsSync(path.join(ctx.wsDir, 'repo-dos', '.git')), 'Cerrar el repositorio toco el disco');

    // Si se oculta la lista, no vuelve a salir sola.
    const header = `[...document.querySelectorAll('.pane-header')].find(e => /^repositories/i.test(e.innerText.trim()))`;
    assert(await ctx.click(header, 5000, { button: 'right' }), 'No se abrio el menu de la lista');
    await ctx.sleep(500); // El menu ignora los clics nada mas abrirse.
    assert(await ctx.click(menuItem('Hide'), 5000), 'No se pudo ocultar la lista');
    assert(await ctx.until(`!(${header})`, 5000), 'La lista no se oculto');
    await ctx.sleep(1500);
    await ctx.reload();
    assert(await ctx.until(`[...document.querySelectorAll('.pane-header')].some(e => /^changes/i.test(e.innerText.trim()))`, 25000), 'Source Control no volvio tras recargar');
    await ctx.sleep(4000);
    assert(!await ctx.ev(`!!(${header})`), 'La lista volvio a salir despues de ocultarla');
    await ctx.snap('shot.png');
  },
};

export const gitSmartCommit = {
  id: 'git-smart-commit',
  lesson: 'Peticion del usuario: commit directo, como en Antigravity',
  title: 'Sin nada preparado, el commit incluye todos los cambios sin preguntar',
  async run(ctx) {
    ctx.git(['init', '-b', 'main']);
    ctx.git(['config', 'user.name', 'Test']);
    ctx.git(['config', 'user.email', 'test@example.com']);
    fs.writeFileSync(path.join(ctx.wsDir, 'a.txt'), 'a\n');
    await ctx.launch();
    assert(await ctx.click(`document.querySelector('.activitybar a.action-label[aria-label*="Source Control"]')`, 8000), 'No se pudo abrir Source Control');
    assert(await ctx.until(`[...document.querySelectorAll('.scm-view .monaco-list-row')].some(r => /a\\.txt/.test(r.innerText))`, 12000), 'No sale a.txt');
    await ctx.click(`document.querySelector('.scm-view .scm-input .view-lines')`, 3000);
    await ctx.typeText('directo');
    await ctx.click(`[...document.querySelectorAll('.scm-view .monaco-button')].find(b => /Commit/.test(b.innerText))`, 3000);
    const done = await ctx.until(() => ctx.git(['log', '--format=%s', '--name-only'], ctx.wsDir, { check: false }).stdout?.replace(/\s+/g, ' ').trim() === 'directo a.txt', 8000);
    await ctx.snap('shot.png');
    assert(done, `El commit no se hizo: ${await ctx.ev(`document.querySelector('.monaco-dialog-box')?.innerText ?? 'sin dialogo'`)}`);
  },
};
