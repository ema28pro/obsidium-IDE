// Escenarios de guardado: Save Workspace As y conflicto al guardar archivo modificado fuera.
import fs from 'node:fs';
import path from 'node:path';
import { assert, assertEq } from '../harness.mjs';

export const saveWorkspaceAs = {
  id: 'save-workspace-as',
  lesson: 'RSCode #1373',
  title: 'Guardar area de trabajo como .code-workspace sin borrar archivos',
  async run(ctx) {
    const f1 = path.join(ctx.wsDir, 'importante.txt');
    const subDir = path.join(ctx.wsDir, 'sub');
    const f2 = path.join(subDir, 'nota.md');
    fs.mkdirSync(subDir, { recursive: true });
    fs.writeFileSync(f1, 'contenido sagrado 12345\n', 'utf8');
    fs.writeFileSync(f2, '# Nota\nno borrar\n', 'utf8');

    await ctx.launch();

    // Ejecutar "Workspaces: Save Workspace As..."
    await ctx.runCommand('Workspaces: Save Workspace As', '^Workspaces: Save Workspace As');
    await ctx.sleep(600);

    // Esperar el dialogo de archivo remoto (SimpleFileDialog en quick-input-widget)
    const inputVal = await ctx.until(`(() => {
      const i = document.querySelector('.quick-input-widget input.input');
      return i && i.getBoundingClientRect().width > 0 ? i.value : null;
    })()`, 8000);
    ctx.note(`valor inicial dialogo guardar: ${JSON.stringify(inputVal)}`);

    assert(inputVal !== false && inputVal !== null, 'No se abrio el dialogo para Guardar area de trabajo como');

    // Escribir ruta dentro de wsDir para no salir del directorio del escenario
    const targetPath = path.join(ctx.wsDir, 'mi-proyecto.code-workspace').replace(/\\/g, '/');
    const targetPosix = /^[A-Za-z]:/.test(targetPath) ? '/' + targetPath : targetPath;
    // Seleccionar todo en el input y escribir la ruta
    await ctx.key('a', 'KeyA', 65, 2);
    await ctx.sleep(100);
    await ctx.typeText(targetPosix);
    await ctx.sleep(400);

    const typedVal = await ctx.ev(`document.querySelector('.quick-input-widget input.input')?.value`);
    ctx.note(`ruta escrita en dialogo: ${JSON.stringify(typedVal)}`);

    // Pulsar boton OK o Enter
    const okClicked = await ctx.click(`[...document.querySelectorAll('.quick-input-widget .monaco-button, .quick-input-widget a.monaco-text-button')].find(e => /^OK$/i.test(e.textContent.trim()))`, 3000);
    if (!okClicked) await ctx.key('Enter', 'Enter', 13, 0, '\r');

    // Esperar a que se cree el archivo o aparezca un aviso/error
    const targetDisk = path.join(ctx.wsDir, 'mi-proyecto.code-workspace');
    await ctx.until(() => fs.existsSync(targetDisk), 8000, 200);
    // Tras guardar, la ventana recarga dentro del area nueva: durante la recarga CDP no responde.
    const reopened = await ctx.until(() => ctx.ev(`location.search.includes('mi-proyecto.code-workspace') && !!document.querySelector('.part.statusbar') && /importante\\.txt/.test(document.querySelector('.explorer-viewlet')?.innerText ?? '')`, 3000).catch(() => false), 20000, 300);
    assert(reopened, 'El area de trabajo guardada no quedo abierta con sus archivos');
    await ctx.snap('shot.png');

    const notices = await ctx.ev(`(() => {
      const nodes = [...document.querySelectorAll('.notifications-toasts, .notification-list-item, .monaco-dialog-box')];
      return nodes.map(n => n.innerText.replace(/\\s+/g, ' ').trim()).filter(Boolean).join(' | ');
    })()`);
    if (notices) ctx.note(`avisos UI: ${notices}`);

    // Verificar que los archivos de la carpeta siguen intactos
    assert(fs.existsSync(f1), 'importante.txt desaparecio tras Save Workspace As');
    assert(fs.existsSync(f2), 'sub/nota.md desaparecio tras Save Workspace As');
    assertEq(fs.readFileSync(f1, 'utf8'), 'contenido sagrado 12345\n', 'contenido de importante.txt');
    assertEq(fs.readFileSync(f2, 'utf8'), '# Nota\nno borrar\n', 'contenido de sub/nota.md');

    // Buscar cualquier .code-workspace creado en wsDir o baseDir
    const wsFiles = [
      ...fs.readdirSync(ctx.wsDir).filter((n) => n.endsWith('.code-workspace')).map((n) => path.join(ctx.wsDir, n)),
      ...fs.readdirSync(ctx.baseDir).filter((n) => n.endsWith('.code-workspace')).map((n) => path.join(ctx.baseDir, n)),
    ];
    ctx.note(`archivos .code-workspace encontrados: ${JSON.stringify(wsFiles)}`);
    assert(wsFiles.length > 0, `No se creo ningun archivo .code-workspace (avisos=${JSON.stringify(notices)})`);

    const raw = fs.readFileSync(wsFiles[0], 'utf8');
    ctx.note(`contenido .code-workspace: ${raw.replace(/\s+/g, ' ').slice(0, 200)}`);
    let parsed;
    try {
      parsed = JSON.parse(raw);
    } catch (e) {
      assert(false, `El archivo .code-workspace no es JSON valido: ${e.message} | contenido=${JSON.stringify(raw)}`);
    }
    assert(Array.isArray(parsed.folders) && parsed.folders.length >= 1, `El .code-workspace no tiene folders validos: ${JSON.stringify(parsed)}`);
  },
};

export const externalSaveConflict = {
  id: 'external-save-conflict',
  lesson: 'RSCode #1492',
  title: 'Editor sucio + cambio externo + Ctrl+S debe avisar y no sobrescribir',
  async run(ctx) {
    const file = path.join(ctx.wsDir, 'doc.txt');
    fs.writeFileSync(file, 'linea 1\nlinea 2 inicial\nlinea 3\n', 'utf8');
    // Desactivar guardado automatico (en VS Code Web suele venir activo por defecto)
    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), JSON.stringify({ 'files.autoSave': 'off' }, null, 2));
    }

    await ctx.launch({ trust: false });
    await ctx.openInExplorer('doc.txt');

    const editorLinesExpr = `([...document.querySelectorAll('.editor-instance .monaco-editor .lines-content > .view-lines')].find(el => el.getBoundingClientRect().width > 50))`;
    const opened = await ctx.until(`/linea\\s+2\\s+inicial/.test((${editorLinesExpr})?.textContent || '')`, 10000);
    if (!opened) throw new Error('No se mostro doc.txt en el editor');

    // Ensuciar el editor
    const clicked = await ctx.click(`(() => {
      const m = ${editorLinesExpr};
      return m && ([...m.querySelectorAll('.view-line')].find(l => /linea\\s+1/.test(l.textContent || '')) || m.querySelector('.view-line'));
    })()`, 5000);
    if (!clicked) throw new Error('No se pudo enfocar el editor de doc.txt');
    await ctx.sleep(200);
    await ctx.key('Home', 'Home', 36, 0);
    await ctx.typeText('MI_EDICION_SUCIA ');
    await ctx.sleep(500);

    const tabCls = await ctx.ev(`document.querySelector('.tab.active')?.className || ''`);
    const isDirty = /\bdirty\b/.test(tabCls);
    const hasEdit = await ctx.ev(`/MI_EDICION_SUCIA/.test((${editorLinesExpr})?.textContent || '')`);
    const diskBeforeExt = fs.readFileSync(file, 'utf8');
    ctx.note(`antes de cambio externo: tabCls=${JSON.stringify(tabCls)}, hasEdit=${hasEdit}, autoSaved=${diskBeforeExt.includes('MI_EDICION_SUCIA')}`);
    if (!isDirty || !hasEdit) throw new Error(`El editor no quedo sucio antes de la prueba (tabCls=${JSON.stringify(tabCls)}, hasEdit=${hasEdit}, autoSaved=${diskBeforeExt.includes('MI_EDICION_SUCIA')})`);

    // Modificar el archivo en disco desde fuera (asegurar mtime posterior)
    await ctx.sleep(1100);
    fs.writeFileSync(file, 'linea 1\nlinea 2 CAMBIO_EXTERNO_VALIOSO\nlinea 3\n', 'utf8');
    await ctx.sleep(1000);

    // Intentar guardar con Ctrl+S
    await ctx.key('s', 'KeyS', 83, 2);
    await ctx.sleep(2000);
    await ctx.snap('shot.png');

    const disk = fs.readFileSync(file, 'utf8');
    const conflictText = await ctx.ev(`(() => {
      const nodes = [...document.querySelectorAll('.notifications-toasts, .notification-list-item, .monaco-dialog-box, .monaco-dialog-modal-block')];
      return nodes.map(n => n.innerText.replace(/\\s+/g, ' ').trim()).filter(Boolean).join(' | ');
    })()`);
    const dirtyAfter = await ctx.ev(`!!document.querySelector('.tab.dirty')`);

    ctx.note(`disco tras Ctrl+S: ${JSON.stringify(disk)}`);
    ctx.note(`dirtyTrasGuardar=${dirtyAfter}, aviso=${JSON.stringify(conflictText)}`);

    assert(
      disk.includes('CAMBIO_EXTERNO_VALIOSO'),
      `Ctrl+S sobrescribio el cambio externo en disco. Contenido actual: ${JSON.stringify(disk)}`
    );
    assert(
      !disk.includes('MI_EDICION_SUCIA'),
      `Ctrl+S escribio la edicion sucia pisando el archivo externo. Contenido actual: ${JSON.stringify(disk)}`
    );
    assert(
      /newer|overwrite|compare|conflict|failed to save|content on disk|revert/i.test(conflictText),
      `No aparecio aviso de conflicto al guardar sobre un cambio externo (dirty=${dirtyAfter}, aviso=${JSON.stringify(conflictText)})`
    );
  },
};

export const workspaceSaveScenarios = [saveWorkspaceAs, externalSaveConflict];
