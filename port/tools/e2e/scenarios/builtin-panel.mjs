// Las extensiones de fabrica salen en el panel, marcadas, y se pueden desactivar; Copilot incluido.
import fs from 'node:fs';
import path from 'node:path';
import { assert, assertEq } from '../harness.mjs';

const VISIBLE = 'e.getBoundingClientRect().width > 0';
const FILAS = `[...document.querySelectorAll('.extensions-viewlet .extension-list-item')].filter(e => ${VISIBLE})`;
const boton = texto => `[...document.querySelectorAll('.extension-editor a.action-label')].find(e => e.textContent.trim() === '${texto}' && !e.classList.contains('disabled') && ${VISIBLE})`;

const AVISO = `[...document.querySelectorAll('.notification-toast')].some(e => e.textContent.includes('Reload the window'))`;
const ESPEJO = `localStorage.getItem('obsidium.chat.disableAIFeatures')`;

// Extension de prueba: da autocompletado y apunta que integradas estan activas.
const ESPIA = `const v = require('vscode'), fs = require('node:fs'), path = require('node:path');
exports.activate = () => {
  v.languages.registerInlineCompletionItemProvider({ pattern: '**' }, { provideInlineCompletionItems: (d, p) => [new v.InlineCompletionItem('OTRO_PROVEEDOR', new v.Range(p, p))] });
  const si = id => !!v.extensions.getExtension(id);
  fs.writeFileSync(path.join(v.workspace.workspaceFolders[0].uri.fsPath, 'espia.txt'), JSON.stringify({ copilot: si('GitHub.copilot-chat'), cuenta: si('vscode.github-authentication'), emmet: si('vscode.emmet'), git: si('vscode.git'), temas: si('vscode.theme-defaults') }));
};
`;

function instalarEspia(ctx) {
  const dir = path.join(ctx.dataDir, 'extensions', 'obsidium-e2e.panel-0.0.1');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({
    name: 'panel', publisher: 'obsidium-e2e', version: '0.0.1', engines: { vscode: '*' },
    main: './extension.js', extensionKind: ['workspace'], activationEvents: ['onStartupFinished'],
    capabilities: { untrustedWorkspaces: { supported: true } },
  }));
  fs.writeFileSync(path.join(dir, 'extension.js'), ESPIA);
}

async function recargarYLeer(ctx) {
  const f = path.join(ctx.wsDir, 'espia.txt');
  fs.rmSync(f, { force: true });
  await ctx.reload();
  assert(await ctx.until(() => fs.existsSync(f), 20000, 250), 'La extension de prueba no arranco tras recargar');
  await ctx.sleep(300);
  const r = JSON.parse(fs.readFileSync(f, 'utf8'));
  ctx.note(JSON.stringify(r));
  return r;
}

async function abrirFicha(ctx, consulta, nombre) {
  if (!await ctx.ev(`!!document.querySelector('.extensions-viewlet .monaco-editor')`)) {
    await ctx.key('X', 'KeyX', 88, 10);
  }
  assert(await ctx.click(`document.querySelector('.extensions-viewlet .monaco-editor')`, 8000), 'No se abrio el panel de extensiones');
  await ctx.key('a', 'KeyA', 65, 2);
  await ctx.typeText(consulta);
  const fila = `${FILAS}.find(e => e.querySelector('.name')?.textContent === '${nombre}')`;
  assert(await ctx.until(`!!(${fila})`, 10000), `No sale ${nombre} en el panel`);
  const marca = await ctx.ev(`(() => { const m = ${fila}.querySelector('.obsidium-builtin'); return !!m && m.getBoundingClientRect().width > 0; })()`);
  assert(marca, `${nombre} sale sin la marca de fabrica`);
  await ctx.click(fila, 5000);
}

export const builtinPanel = {
  id: 'builtin-panel',
  lesson: 'Las extensiones de fabrica estaban escondidas y no se podian desactivar a la vista',
  title: 'Las de fabrica salen marcadas en su apartado plegado, y una se desactiva desde su ficha',
  async run(ctx) {
    instalarEspia(ctx);
    await ctx.launch({ trust: true });
    await ctx.key('X', 'KeyX', 88, 10);
    const apartado = `[...document.querySelectorAll('.extensions-viewlet .pane-header')].find(e => /^Built-in/.test(e.textContent.trim()))`;
    assert(await ctx.until(`${FILAS}.length > 0 && !!(${apartado})`, 10000), 'Falta el apartado Built-in');
    const leer = () => ctx.ev(`${FILAS}.map(e => [e.querySelector('.name').textContent, getComputedStyle(e.querySelector('.obsidium-builtin')).display !== 'none'])`);
    assertEq((await leer()).join(';'), 'panel,false', 'con el apartado plegado solo salen las del usuario, sin marca');
    assertEq(await ctx.ev(`${apartado}.getAttribute('aria-expanded')`), 'false', 'el apartado empieza plegado');
    await ctx.snap('plegado.png');
    await ctx.click(apartado, 5000);
    assert(await ctx.until(`${FILAS}.length > 2`, 8000), 'El apartado no muestra las de fabrica al abrirlo');
    const filas = await leer();
    ctx.note(JSON.stringify(filas));
    assert(filas.slice(1).every(f => f[1]), 'alguna de fabrica sale sin marca');
    await ctx.snap('shot.png');

    await abrirFicha(ctx, '@installed emmet', 'Emmet');
    assert(await ctx.click(boton('Disable'), 8000), 'Emmet no se puede desactivar');
    await ctx.sleep(1000);
    assertEq((await recargarYLeer(ctx)).emmet, false, 'Emmet activo tras desactivarlo');
  },
};

export const copilotPanel = {
  id: 'copilot-panel',
  lesson: 'Copilot no se podia desactivar como las demas, y al volver a activarlo se quedaba apagado',
  title: 'Copilot se desactiva y se activa desde su ficha; la cuenta y el autocompletado de otra extension siguen',
  async run(ctx) {
    instalarEspia(ctx);
    fs.writeFileSync(path.join(ctx.wsDir, 'a.txt'), 'hola\n');
    await ctx.launch({ trust: true });
    await abrirFicha(ctx, '@installed copilot', 'GitHub Copilot');
    assert(await ctx.click(boton('Disable'), 8000), 'Copilot no se puede desactivar');
    assert(await ctx.until(AVISO, 8000), 'No salio el aviso de recargar');
    assertEq(await ctx.ev(ESPEJO), 'true', 'ajuste guardado');
    await ctx.sleep(500);
    let r = await recargarYLeer(ctx);
    assertEq(r.copilot, false, 'Copilot activo tras desactivarlo');
    assertEq(r.cuenta, true, 'inicio de sesion de GitHub');
    assertEq(await ctx.ev('globalThis.__OBSIDIUM_CHAT_ENABLED__'), false, 'chat cargado con Copilot desactivado');

    await ctx.key('p', 'KeyP', 80, 2);
    await ctx.sleep(500);
    await ctx.typeText('a.txt');
    await ctx.sleep(1000);
    await ctx.key('Enter', 'Enter', 13, 0);
    assert(await ctx.click(`document.querySelector('.editor-instance .view-line')`, 8000), 'No se abrio a.txt');
    await ctx.key('End', 'End', 35, 0);
    await ctx.typeText('x');
    assert(await ctx.until(`document.querySelector('.editor-instance .view-lines')?.textContent.includes('OTRO_PROVEEDOR') ?? false`, 8000), 'Sin Copilot no sale el autocompletado de otra extension');
    await ctx.snap('shot.png');

    await abrirFicha(ctx, '@installed copilot', 'GitHub Copilot');
    assert(await ctx.click(boton('Enable'), 8000), 'Copilot no se puede volver a activar');
    assert(await ctx.until(AVISO, 8000), 'No salio el aviso de recargar');
    assertEq(await ctx.ev(ESPEJO), 'false', 'ajuste guardado');
    await ctx.sleep(500);
    r = await recargarYLeer(ctx);
    assertEq(r.copilot, true, 'Copilot tras volver a activarlo');
    assertEq(await ctx.ev('globalThis.__OBSIDIUM_CHAT_ENABLED__'), true, 'chat tras volver a activar Copilot');
  },
};

export const themePack = {
  id: 'theme-pack',
  lesson: 'Cada tema de fabrica era una extension: doce filas en el panel',
  title: 'Los temas van en una sola extension que no se desactiva, y se ven un tema y los iconos de archivo',
  async run(ctx) {
    fs.writeFileSync(path.join(ctx.wsDir, 'a.js'), '1\n');
    fs.mkdirSync(path.join(ctx.dataDir, 'Machine'), { recursive: true });
    fs.writeFileSync(path.join(ctx.dataDir, 'Machine', 'settings.json'), JSON.stringify({ 'workbench.colorTheme': 'Monokai' }));
    await ctx.launch({ trust: true });
    assert(await ctx.until(`getComputedStyle(document.querySelector('.monaco-workbench')).getPropertyValue('--vscode-editor-background').trim() === '#272822'`, 15000), 'No se aplico Monokai');
    const icono = `(() => { const e = document.querySelector('.explorer-folders-view .monaco-icon-label.js-ext-file-icon'); return e ? getComputedStyle(e, '::before').fontFamily : ''; })()`;
    assert(await ctx.until(`${icono}.includes('seti')`, 10000), `Sin iconos de archivo: ${await ctx.ev(icono)}`);
    await abrirFicha(ctx, '@installed theme', 'Theme Pack');
    await ctx.sleep(1500);
    const nombres = await ctx.ev(`${FILAS}.map(e => e.querySelector('.name').textContent)`);
    ctx.note(JSON.stringify(nombres));
    assertEq(nombres.filter(n => /theme/i.test(n)).join(), 'Theme Pack', 'filas de temas');
    assertEq(await ctx.ev(`!!(${boton('Disable')})`), false, 'boton Disable en el paquete de temas');
    await ctx.snap('shot.png');
  },
};

// Las del usuario tambien se apagan, asi que el estado se lee en la lista y no con la extension de prueba.
export const disableAll = {
  id: 'disable-all',
  lesson: 'El menu del panel solo apagaba las extensiones del usuario',
  title: 'El menu de los tres puntos apaga todas, tambien las de fabrica, y Enable All las devuelve',
  async run(ctx) {
    instalarEspia(ctx);
    await ctx.launch({ trust: true });
    const espia = path.join(ctx.wsDir, 'espia.txt');
    assert(await ctx.until(() => fs.existsSync(espia), 15000, 250), 'La extension de prueba no arranco');
    await ctx.key('X', 'KeyX', 88, 10);
    await ctx.until(`${FILAS}.length > 0`, 8000);
    const menu = async texto => {
      const item = `[...document.querySelectorAll('.shadow-root-host')].flatMap(h => [...(h.shadowRoot?.querySelectorAll('.action-item') ?? [])]).concat([...document.querySelectorAll('.monaco-menu .action-item')]).find(e => e.textContent.trim() === '${texto}')`;
      assert(await ctx.click(`document.querySelector('.part.sidebar .composite.title .codicon-toolbar-more')`, 5000), 'Falta el menu de los tres puntos');
      assert(await ctx.until(`!!(${item})`, 4000), `El menu no tiene ${texto}`);
      await ctx.sleep(400);
      if (texto.includes('Including')) await ctx.snap('menu.png');
      await ctx.click(item, 4000);
    };
    await menu('Disable All Extensions, Including Built-in');
    assert(await ctx.click(`[...document.querySelectorAll('.monaco-dialog-box .monaco-button')].find(e => e.textContent.trim() === 'Disable All')`, 6000), 'No pide confirmacion');
    await ctx.sleep(4000);
    fs.rmSync(espia, { force: true });
    await ctx.reload();
    await ctx.sleep(4000);
    assertEq(fs.existsSync(espia), false, 'la extension del usuario arranco tras apagar todas');
    if (!await ctx.ev(`!!document.querySelector('.extensions-viewlet .extension-list-item')`)) await ctx.key('X', 'KeyX', 88, 10);
    await ctx.until(`${FILAS}.length > 0`, 8000);
    await ctx.snap('shot.png');
    for (const [consulta, nombre, apagada] of [['emmet', 'Emmet', true], ['git', 'Git', true], ['theme pack', 'Theme Pack', false]]) {
      await ctx.click(`document.querySelector('.extensions-viewlet .monaco-editor')`, 5000);
      await ctx.key('a', 'KeyA', 65, 2);
      await ctx.typeText(`@installed ${consulta}`);
      const fila = `${FILAS}.find(e => e.querySelector('.name')?.textContent === '${nombre}')`;
      assert(await ctx.until(`!!(${fila})`, 8000), `No sale ${nombre}`);
      assertEq(await ctx.ev(`!!${fila}.closest('.disabled')`), apagada, `${nombre} apagada`);
    }
    await menu('Enable All Extensions');
    await ctx.sleep(3000);
    const r = await recargarYLeer(ctx);
    assertEq([r.cuenta, r.emmet, r.git, r.temas].join(), 'true,true,true,true', 'extensiones tras activar todas');
    if (await ctx.ev(`globalThis.__OBSIDIUM_CHAT_ENABLED__`)) assertEq(r.copilot, true, 'Copilot tras activar todas');
    else assertEq(r.copilot, false, 'Copilot activo sin su chat');
  },
};
