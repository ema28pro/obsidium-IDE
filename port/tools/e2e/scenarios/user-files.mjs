// Los ajustes en archivos normales (userFiles.ts), y el paso desde la base de datos del navegador.
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';
import { databaseFile } from './native-window.mjs';

const LESSON = 'Los ajustes vivian en la base de datos de WebView2: no se podian copiar a otro equipo y se perdian al limpiarla';
const visible = `document.querySelector('.part.statusbar')?.getBoundingClientRect().height > 0`;
const hidden = '{ "workbench.statusBar.visible": false }';

/** Deja la base de datos como la de una version anterior, sin pasar a archivos. */
async function seedOld(ctx) {
  await ctx.launch();
  await databaseFile(ctx, 'settings.json', hidden);
  await databaseFile(ctx, 'keybindings.json', '[{ "key": "f8", "command": "viejo" }]');
  await databaseFile(ctx, 'snippets/go.json', '{ "viejo": {} }');
  await ctx.ev(`localStorage.removeItem('obsidium.userFiles.migrated')`);
}

export const userFiles = {
  id: 'user-files',
  lesson: LESSON,
  title: 'Los ajustes pasan a archivos una sola vez, y se pueden editar desde dentro y desde fuera',
  async run(ctx) {
    const user = path.join(ctx.dataDir, 'User'), settings = path.join(user, 'settings.json');
    await seedOld(ctx);
    assert(!fs.existsSync(settings), 'Los ajustes ya estaban en disco');
    await ctx.cdp('Page.reload');
    await ctx.sleep(600);
    assert(await ctx.until(() => fs.existsSync(path.join(user, 'snippets/go.json')), 20000), 'No se copiaron los fragmentos');
    assert(fs.readFileSync(settings, 'utf8') === hidden && /viejo/.test(fs.readFileSync(path.join(user, 'keybindings.json'), 'utf8')), 'No se copiaron igual los ajustes o los atajos');
    assert(await ctx.until(`!!document.querySelector('.monaco-workbench .part.activitybar') && !(${visible})`, 15000), 'No se aplican los ajustes copiados');

    // Desde fuera, con otro programa.
    await ctx.sleep(1500);
    fs.writeFileSync(settings, '{ "workbench.statusBar.visible": true }');
    assert(await ctx.until(visible, 8000), 'No se entera de un cambio hecho desde fuera');
    // Desde dentro.
    await ctx.runCommand('View: Toggle Status Bar Visibility');
    assert(await ctx.until(() => /"workbench.statusBar.visible": false/.test(fs.readFileSync(settings, 'utf8')), 8000), `No se guardo en el archivo: ${fs.readFileSync(settings, 'utf8')}`);
    assert(!fs.readdirSync(user).some(name => name.endsWith('.vsctmp')), 'Quedo un temporal');

    // Borrarlo es volver a los de fabrica: no reaparecen los viejos.
    fs.rmSync(settings);
    await ctx.reload();
    assert(await ctx.ev(visible) && !fs.existsSync(settings), 'Volvieron los ajustes viejos');
    assert(await databaseFile(ctx, 'settings.json') === hidden, 'Se perdio el respaldo de la base de datos');
  },
};

export const userFilesFailed = {
  id: 'user-files-failed',
  lesson: LESSON,
  title: 'Si no se pueden copiar a archivos, los ajustes siguen funcionando y se intenta otra vez',
  async run(ctx) {
    const user = path.join(ctx.dataDir, 'User'), settings = path.join(user, 'settings.json');
    await seedOld(ctx);
    fs.mkdirSync(path.join(user, 'snippets/go.json'), { recursive: true }); // Una carpeta donde tiene que ir el archivo.
    await ctx.cdp('Page.reload');
    await ctx.sleep(600);
    assert(await ctx.until(`!!document.querySelector('.monaco-workbench .part.activitybar') && !(${visible})`, 20000), 'Se perdieron los ajustes');
    await ctx.sleep(500);
    assert(!fs.existsSync(settings), 'Quedo una copia a medias');
    fs.rmdirSync(path.join(user, 'snippets/go.json'));
    await ctx.cdp('Page.reload');
    await ctx.sleep(600);
    assert(await ctx.until(() => fs.existsSync(path.join(user, 'snippets/go.json')) && fs.existsSync(settings), 20000), 'No lo intento otra vez');
  },
};
