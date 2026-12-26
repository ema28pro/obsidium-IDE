// Escenarios de editor: codificaciones/BOM/CRLF, teclado espanol AltGr y JSON de una linea de 5 MB.
import fs from 'node:fs';
import path from 'node:path';
import { assert, assertEq } from '../harness.mjs';

export const encodings = {
  id: 'encodings',
  lesson: 'SideX #90, Codetta #3',
  title: 'UTF-8 con BOM, UTF-16 LE, Windows-1252 y conservacion de BOM y CRLF al guardar',
  async run(ctx) {
    const fBom = path.join(ctx.wsDir, 'utf8bom.txt');
    const fU16 = path.join(ctx.wsDir, 'utf16le.txt');
    const fW1252 = path.join(ctx.wsDir, 'win1252.txt');

    // UTF-8 con BOM + CRLF
    fs.writeFileSync(fBom, Buffer.concat([
      Buffer.from([0xEF, 0xBB, 0xBF]),
      Buffer.from('España cañón\r\nsegunda línea\r\n', 'utf8'),
    ]));
    // UTF-16 LE con BOM + CRLF
    fs.writeFileSync(fU16, Buffer.concat([
      Buffer.from([0xFF, 0xFE]),
      Buffer.from('Árbol pingüino\r\nlínea dos\r\n', 'utf16le'),
    ]));
    // Windows-1252: "Cañón €uro\r\n" (0x80 = € en cp1252)
    fs.writeFileSync(fW1252, Buffer.from([
      0x43, 0x61, 0xF1, 0xF3, 0x6E, 0x20, 0x80, 0x75, 0x72, 0x6F, 0x0D, 0x0A,
    ]));

    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), JSON.stringify({ 'files.autoSave': 'off' }, null, 2));
    }

    await ctx.launch({ trust: false });

    const editorLinesExpr = `([...document.querySelectorAll('.editor-instance .monaco-editor .lines-content > .view-lines')].find(el => el.getBoundingClientRect().width > 50))`;
    const getEditorText = () => ctx.ev(`((${editorLinesExpr})?.textContent || '').replace(/\\u00a0/g, ' ')`);
    const getStatusText = () => ctx.ev(`[...document.querySelectorAll('.statusbar-item')].map(e => e.innerText.trim()).join(' | ')`);

    // 1. UTF-8 con BOM + CRLF: verificar lectura, editar, guardar y comprobar BOM + CRLF en disco
    await ctx.openInExplorer('utf8bom.txt');
    const bomLoaded = await ctx.until(async () => /España cañón/.test(await getEditorText()), 8000);
    const bomText = await getEditorText();
    const bomStatus = await getStatusText();
    ctx.note(`utf8bom texto=${JSON.stringify(bomText)} status=${JSON.stringify(bomStatus)}`);
    assert(bomLoaded, `utf8bom.txt no mostro 'España cañón': ${JSON.stringify(bomText)}`);

    // Editar y guardar utf8bom.txt
    await ctx.click(`(${editorLinesExpr})?.querySelector('.view-line')`, 4000);
    await ctx.sleep(150);
    await ctx.key('Home', 'Home', 36, 0);
    await ctx.typeText('OK ');
    await ctx.sleep(300);
    await ctx.key('s', 'KeyS', 83, 2);
    await ctx.until(() => !fs.readFileSync(fBom).equals(Buffer.concat([
      Buffer.from([0xEF, 0xBB, 0xBF]),
      Buffer.from('España cañón\r\nsegunda línea\r\n', 'utf8'),
    ])), 6000);
    await ctx.sleep(400);

    const savedBuf = fs.readFileSync(fBom);
    const hasBom = savedBuf.length >= 3 && savedBuf[0] === 0xEF && savedBuf[1] === 0xBB && savedBuf[2] === 0xBF;
    const savedStr = savedBuf.subarray(hasBom ? 3 : 0).toString('utf8');
    const hasCrlf = savedStr.includes('\r\n');
    const hasLoneLf = savedStr.replace(/\r\n/g, '').includes('\n');
    ctx.note(`utf8bom guardado: hasBom=${hasBom}, hasCrlf=${hasCrlf}, hasLoneLf=${hasLoneLf}, contenido=${JSON.stringify(savedStr)}`);
    assert(hasBom, `Se perdio el BOM UTF-8 al guardar utf8bom.txt. Primeros bytes: ${savedBuf.subarray(0, 6).toString('hex')}`);
    assert(hasCrlf && !hasLoneLf, `No se conservo CRLF al guardar utf8bom.txt: ${JSON.stringify(savedStr)}`);
    assert(savedStr.includes('OK España cañón'), `Texto editado no se guardo correctamente: ${JSON.stringify(savedStr)}`);

    // 2. UTF-16 LE
    await ctx.openInExplorer('utf16le.txt');
    const u16Loaded = await ctx.until(async () => /Árbol pingüino/.test(await getEditorText()), 8000);
    const u16Text = await getEditorText();
    const u16Status = await getStatusText();
    ctx.note(`utf16le texto=${JSON.stringify(u16Text)} status=${JSON.stringify(u16Status)}`);
    assert(u16Loaded, `utf16le.txt no mostro 'Árbol pingüino': ${JSON.stringify(u16Text)}`);

    // 3. Windows-1252 (Reopen with Encoding -> Windows 1252)
    await ctx.openInExplorer('win1252.txt');
    await ctx.sleep(400);
    await ctx.runCommand('Change File Encoding', '^Change File Encoding');
    await ctx.sleep(400);
    const reopenClicked = await ctx.click(`[...document.querySelectorAll('.quick-input-list .monaco-list-row')].find(r => /Reopen with Encoding/i.test(r.innerText))`, 5000);
    if (!reopenClicked) throw new Error('No aparecio la opcion Reopen with Encoding');
    await ctx.sleep(300);
    await ctx.typeText('windows1252');
    await ctx.sleep(400);
    const cpClicked = await ctx.click(`[...document.querySelectorAll('.quick-input-list .monaco-list-row')].find(r => /Windows 1252|windows1252/i.test(r.innerText))`, 5000);
    if (!cpClicked) await ctx.key('Enter', 'Enter', 13, 0, '\r');

    const w1252Loaded = await ctx.until(async () => /Cañón €uro/.test(await getEditorText()), 8000);
    const w1252Text = await getEditorText();
    const w1252Status = await getStatusText();
    await ctx.snap('shot.png');
    ctx.note(`win1252 texto=${JSON.stringify(w1252Text)} status=${JSON.stringify(w1252Status)}`);
    assert(w1252Loaded, `win1252.txt reabierto en Windows-1252 no mostro 'Cañón €uro': ${JSON.stringify(w1252Text)}`);
  },
};

export const altgrAndSpanish = {
  id: 'altgr-and-spanish',
  lesson: 'RSCode #1464, RSCode #1460',
  title: 'AltGr (Ctrl+Alt + texto) y espanol en editor y terminal integrado',
  async run(ctx) {
    const editorFile = path.join(ctx.wsDir, 'teclado.txt');
    const termOutFile = path.join(ctx.wsDir, 'term_out.txt');
    fs.writeFileSync(editorFile, '', 'utf8');
    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), JSON.stringify({
        'files.autoSave': 'off',
        'editor.autoClosingBrackets': 'never',
        'git.openRepositoryInParentFolders': 'never',
      }, null, 2));
    }

    await ctx.launch({ trust: true });

    // Eventos tipo AltGr (modifiers: 3 = Alt|Ctrl, con text) + teclas espanolas (n con tilde, a acentuada)
    const keys = [
      { ch: '@', code: 'Digit2', vk: 50, mod: 3 },
      { ch: '#', code: 'Digit3', vk: 51, mod: 3 },
      { ch: '{', code: 'Quote', vk: 222, mod: 3 },
      { ch: '}', code: 'Backslash', vk: 220, mod: 3 },
      { ch: '[', code: 'BracketLeft', vk: 186, mod: 3 },
      { ch: ']', code: 'BracketRight', vk: 187, mod: 3 },
      { ch: '\\', code: 'Backquote', vk: 220, mod: 3 },
      { ch: '|', code: 'Digit1', vk: 49, mod: 3 },
      { ch: '~', code: 'Digit4', vk: 52, mod: 3 },
      { ch: '`', code: 'Backslash', vk: 191, mod: 3 },
      { ch: 'ñ', code: 'Semicolon', vk: 192, mod: 0 },
      { ch: 'á', code: 'KeyA', vk: 65, mod: 0 },
    ];
    const expectedChars = keys.map((k) => k.ch);

    async function sendAllKeys() {
      for (const k of keys) {
        await ctx.key(k.ch, k.code, k.vk, k.mod, k.ch);
        await ctx.sleep(60);
      }
    }

    // 1. Probar en el editor
    await ctx.openInExplorer('teclado.txt');
    const editorLinesExpr = `([...document.querySelectorAll('.editor-instance .monaco-editor .lines-content > .view-lines')].find(el => el.getBoundingClientRect().width > 50))`;
    await ctx.click(`(${editorLinesExpr})`, 5000);
    await ctx.sleep(200);
    await sendAllKeys();
    await ctx.sleep(400);

    const quickOpenPoppedEditor = await ctx.ev(`(() => {
      const q = document.querySelector('.quick-input-widget');
      return !!(q && q.style.display !== 'none' && q.getBoundingClientRect().height > 0);
    })()`);
    const editorGroupsAfter = await ctx.ev(`document.querySelectorAll('.editor-group-container').length`);
    await ctx.key('s', 'KeyS', 83, 2);
    await ctx.until(() => fs.statSync(editorFile).size > 0, 10000, 100);
    const editorDisk = fs.readFileSync(editorFile, 'utf8');
    const editorDom = await ctx.ev(`((${editorLinesExpr})?.textContent || '').replace(/\\u00a0/g, ' ')`);
    ctx.note(`editor disco=${JSON.stringify(editorDisk)} dom=${JSON.stringify(editorDom)} quickOpen=${quickOpenPoppedEditor} grupos=${editorGroupsAfter}`);

    // 2. Probar en el terminal integrado
    await ctx.runCommand('Terminal: Create New Terminal', '^Terminal: Create New Terminal');
    const termReady = await ctx.until(`!!document.querySelector('.terminal-wrapper .xterm-helper-textarea, .terminal .xterm')`, 12000);
    assert(termReady, 'No se abrio el terminal integrado');
    await ctx.sleep(2500);
    // Enfocar el terminal haciendo clic en su contenedor
    await ctx.click(`document.querySelector('.terminal-wrapper .xterm-screen, .terminal .xterm')`, 5000);
    await ctx.sleep(300);

    // En PowerShell, entre comillas simples todos estos simbolos son literales
    await ctx.typeText("[IO.File]::WriteAllText((Join-Path $PWD term_out.txt),'");
    await ctx.sleep(150);
    await sendAllKeys();
    await ctx.sleep(150);
    await ctx.typeText("')");
    await ctx.sleep(150);
    await ctx.key('Enter', 'Enter', 13, 0, '\r');

    const termWrote = await ctx.until(() => fs.existsSync(termOutFile) && fs.statSync(termOutFile).size > 0, 10000, 200);
    await ctx.sleep(400);
    await ctx.snap('shot.png');

    const termDisk = termWrote ? fs.readFileSync(termOutFile, 'utf8').replace(/^\uFEFF/, '') : '';
    ctx.note(`terminal term_out.txt=${JSON.stringify(termDisk)} (existe=${termWrote})`);

    const missingEditor = expectedChars.filter((c) => !editorDisk.includes(c));
    const missingTerm = expectedChars.filter((c) => !termDisk.includes(c));

    assert(!quickOpenPoppedEditor, 'Un atajo abrio el quick-input al pulsar teclas AltGr en el editor');
    assert(editorGroupsAfter === 1, `Un atajo dividio el editor al pulsar teclas AltGr (grupos=${editorGroupsAfter})`);
    assert(missingEditor.length === 0, `En el editor faltaron caracteres AltGr/espanol: ${JSON.stringify(missingEditor)} (obtenido=${JSON.stringify(editorDisk)})`);
    assert(termWrote, 'El comando en el terminal integrado no escribio term_out.txt');
    assert(missingTerm.length === 0, `En el terminal faltaron caracteres AltGr/espanol: ${JSON.stringify(missingTerm)} (obtenido=${JSON.stringify(termDisk)})`);
  },
};

export const deadBacktick = {
  id: 'dead-backtick',
  lesson: 'En el teclado latinoamericano ` es Ctrl+Alt+}, una tecla muerta: no escribe hasta la siguiente pulsacion',
  title: 'La comilla ` se escribe con Ctrl+Alt+} en cualquier tipo de archivo',
  async run(ctx) {
    const user = path.join(ctx.dataDir, 'User');
    const settings = JSON.stringify({ 'editor.autoClosingQuotes': 'never', 'editor.quickSuggestions': false });
    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), settings);
    }
    // Los de Jupyter en archivos con celdas: `]` esta en esa misma tecla y no debe quedarsela.
    fs.writeFileSync(path.join(user, 'keybindings.json'), JSON.stringify(['[', ']', '\\'].map(key => ({ key: `ctrl+alt+${key}`, command: 'workbench.action.showCommands', when: 'editorTextFocus' }))));
    const names = ['a.txt', 'b.md', 'c.ts', 'd.py', 'e.json', 'f.html'];
    for (const name of names) fs.writeFileSync(path.join(ctx.wsDir, name), '');
    await ctx.launch();

    const editor = `[...document.querySelectorAll('.editor-instance .view-lines')].find(el => el.getBoundingClientRect().width > 50)`;
    const dead = async () => {
      for (const type of ['rawKeyDown', 'keyUp']) {
        await ctx.cdp('Input.dispatchKeyEvent', { type, key: 'Dead', code: 'Backslash', windowsVirtualKeyCode: 191, nativeVirtualKeyCode: 191, modifiers: 3 });
      }
    };
    const wrong = [];
    for (const name of names) {
      await ctx.openInExplorer(name);
      await ctx.until(`document.querySelector('.tab.active')?.innerText.includes('${name}') && !!(${editor})`, 5000);
      await ctx.click(editor, 5000);
      await dead();
      await ctx.key('`', 'Space', 32, 0, '`'); // Una, con espacio.
      await ctx.key('x', 'KeyX', 88, 0, 'x');
      await dead();
      await ctx.key('`', 'Backslash', 191, 3, '``'); // Dos, repitiendola.
      const text = `(${editor})?.textContent`;
      if (!await ctx.until(`${text} === '\`x\`\`'`, 3000)) wrong.push(`${name}: ${JSON.stringify(await ctx.ev(text))}`);
    }
    assert(!await ctx.ev(`[...document.querySelectorAll('.quick-input-widget')].some(el => el.getBoundingClientRect().height > 0)`), 'Un atajo se quedo con la tecla');
    assert(!wrong.length, `No se escribio bien en: ${wrong.join(', ')}`);
  },
};

export const longLineJson = {
  id: 'long-line-json',
  lesson: 'RSCode #1421, RSCode #1013',
  title: 'Abrir un JSON de una sola linea de 5 MB sin congelar la pagina (< 1 s)',
  async run(ctx) {
    const file = path.join(ctx.wsDir, 'grande.json');
    const chunk = '{"id":123456,"nombre":"elemento_obsidium_largo","activo":true,"valor":98765},';
    const targetBytes = 5 * 1024 * 1024 + 64 * 1024;
    const count = Math.ceil(targetBytes / chunk.length);
    const jsonText = '{"items":[' + chunk.repeat(count) + '{"id":0}]}';
    fs.writeFileSync(file, jsonText, 'utf8');
    const sizeBytes = fs.statSync(file).size;
    ctx.note(`grande.json creado: ${(sizeBytes / (1024 * 1024)).toFixed(2)} MB, saltos de linea=${jsonText.includes('\n')}`);
    assert(sizeBytes >= 5 * 1024 * 1024 && !jsonText.includes('\n'), 'El archivo de prueba debe ser >= 5 MB y de una sola linea');

    await ctx.launch({ trust: false });

    const tOpen0 = Date.now();
    await ctx.openInExplorer('grande.json', 15000);
    const editorLinesExpr = `([...document.querySelectorAll('.editor-instance .monaco-editor .lines-content > .view-lines')].find(el => el.getBoundingClientRect().width > 50))`;
    const rendered = await ctx.until(`/"items"/.test((${editorLinesExpr})?.textContent || '')`, 15000);
    const openMs = Date.now() - tOpen0;
    ctx.note(`grande.json renderizado=${rendered} en ${openMs}ms`);
    assert(rendered, 'grande.json no mostro su contenido en el editor');

    await ctx.sleep(500);

    // Medir latencia real del hilo principal (eval + requestAnimationFrame) tras abrir
    const latencies = [];
    for (let i = 0; i < 3; i++) {
      const t0 = Date.now();
      await ctx.ev(`new Promise(r => requestAnimationFrame(() => r(document.title)))`, 5000);
      latencies.push(Date.now() - t0);
      await ctx.sleep(150);
    }
    const maxMs = Math.max(...latencies);
    await ctx.snap('shot.png');
    ctx.note(`latencias tras abrir (ms): ${JSON.stringify(latencies)} (max=${maxMs}ms)`);
    assert(maxMs < 1000, `La pagina tardo demasiado en responder tras abrir JSON de 5 MB: max=${maxMs}ms (${JSON.stringify(latencies)})`);
  },
};

export const editorScenarios = [encodings, altgrAndSpanish, longLineJson];
