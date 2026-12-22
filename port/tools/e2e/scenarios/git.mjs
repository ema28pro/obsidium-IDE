// Escenarios de Git: diff con cambio externo y staging parcial por fragmentos.
import fs from 'node:fs';
import path from 'node:path';
import { assert, fail } from '../harness.mjs';

export const diffExternalChange = {
  id: 'diff-external-change',
  lesson: 'RSCode #1492',
  title: 'Diff de Git no debe pisar silenciosamente un cambio externo',
  async run(ctx) {
    const file = path.join(ctx.wsDir, 'demo.txt');
    ctx.git(['init']);
    ctx.git(['config', 'user.name', 'Test']);
    ctx.git(['config', 'user.email', 'test@example.com']);
    fs.writeFileSync(file, 'linea 1\nlinea 2 original\nlinea 3\nlinea 4\nlinea 5\n', 'utf8');
    ctx.git(['add', 'demo.txt']);
    ctx.git(['commit', '-m', 'init']);
    // Modificar archivo para que aparezca en Cambios de Git
    fs.writeFileSync(file, 'linea 1\nlinea 2 cambiada\nlinea 3\nlinea 4\nlinea 5\n', 'utf8');

    await ctx.launch();

    // Esperar a que Git detecte el repositorio
    const branch = await ctx.until(`[...document.querySelectorAll('.statusbar-item')].map(e => e.innerText.trim()).find(t => /^(master|main)\\b/.test(t))`, 15000);
    assert(branch, 'Git no detecto la rama del repositorio en la barra de estado');
    ctx.note(`rama detectada: ${branch}`);

    // Abrir panel de Control de Codigo Fuente
    const scmClicked = await ctx.click(`document.querySelector('.activitybar a.action-label[aria-label*="Source Control"]')`, 6000);
    if (!scmClicked) await ctx.key('G', 'KeyG', 71, 10);
    await ctx.sleep(600);

    const scmRowExpr = `[...document.querySelectorAll('.scm-view .monaco-list-row, .pane-body .monaco-list-row')].find(r => /demo\\.txt/.test(r.innerText) && r.getBoundingClientRect().width > 0)`;
    const clickedRow = await ctx.click(scmRowExpr, 12000);
    if (!clickedRow) throw new Error('No se encontro demo.txt en la lista de cambios de Git');

    // Confirmar que se abrio el editor diff y muestra la linea modificada (excluye .view-zones inline)
    const modLinesExpr = `document.querySelector('.monaco-diff-editor .editor.modified .lines-content > .view-lines')`;
    const diffReady = await ctx.until(`(() => {
      const m = ${modLinesExpr};
      return !!(m && /linea\\s+2\\s+cambiada/.test(m.textContent || ''));
    })()`, 12000);
    if (!diffReady) {
      const diag = await ctx.ev(`[...document.querySelectorAll('.view-lines')].map(e => ({ cls: e.parentElement?.className, w: Math.round(e.getBoundingClientRect().width), txt: (e.textContent || '').slice(0, 80) }))`);
      throw new Error(`El editor diff no mostro demo.txt modificado. diag=${JSON.stringify(diag)}`);
    }
    ctx.note('diff abierto con demo.txt');

    // Cambio externo en disco mientras el diff esta abierto
    fs.writeFileSync(file, 'linea 1\nlinea 2 cambiada\nlinea 3\nlinea 4 CAMBIO_EXTERNO_CRITICO\nlinea 5\n', 'utf8');
    await ctx.sleep(1500);

    const syncedBeforeEdit = await ctx.ev(`/CAMBIO_EXTERNO_CRITICO/.test((${modLinesExpr})?.textContent || '')`);
    ctx.note(`cambio externo visible en diff antes de editar: ${syncedBeforeEdit}`);

    // Enfocar linea 1 del panel modificado, editar y guardar
    const lineClicked = await ctx.click(`(() => {
      const m = ${modLinesExpr};
      if (!m) return null;
      return [...m.querySelectorAll('.view-line')].find(l => /linea\\s+1/.test(l.textContent || '')) || m.querySelector('.view-line');
    })()`, 5000);
    if (!lineClicked) throw new Error('No se pudo hacer clic en la linea del panel modificado del diff');
    await ctx.sleep(200);
    await ctx.key('Home', 'Home', 36, 0);
    await ctx.typeText('EDICION_DIFF ');
    await ctx.sleep(400);

    const editedInDom = await ctx.ev(`/EDICION_DIFF/.test((${modLinesExpr})?.textContent || '')`);
    if (!editedInDom) throw new Error('La edicion EDICION_DIFF no entro en el editor diff');

    await ctx.key('s', 'KeyS', 83, 2);
    await ctx.sleep(1800);
    await ctx.snap('shot.png');

    const disk = fs.readFileSync(file, 'utf8');
    const conflictText = await ctx.ev(`(() => {
      const nodes = [...document.querySelectorAll('.notifications-toasts, .notification-list-item, .monaco-dialog-box, .monaco-dialog-modal-block')];
      return nodes.map(n => n.innerText.replace(/\\s+/g, ' ').trim()).filter(Boolean).join(' | ');
    })()`);
    const dirtyAfterSave = await ctx.ev(`!!document.querySelector('.tab.dirty')`);

    ctx.note(`disco tras guardar: ${JSON.stringify(disk)}`);
    ctx.note(`dirty=${dirtyAfterSave}, aviso=${JSON.stringify(conflictText)}`);

    assert(
      disk.includes('CAMBIO_EXTERNO_CRITICO'),
      `Se piso silenciosamente el cambio externo en demo.txt. Contenido en disco: ${JSON.stringify(disk)}`
    );

    const hasConflictNotice = /newer|overwrite|compare|conflict|failed to save|content on disk/i.test(conflictText);
    assert(
      disk.includes('EDICION_DIFF') || hasConflictNotice,
      `El guardado no conservo la edicion ni mostro aviso de conflicto (dirty=${dirtyAfterSave}, aviso=${JSON.stringify(conflictText)})`
    );
  },
};

export const stageTwoHunks = {
  id: 'stage-two-hunks',
  lesson: 'RSCode #719',
  title: 'Preparar un segundo fragmento no debe quitar el primero',
  async run(ctx) {
    const file = path.join(ctx.wsDir, 'hunks.txt');
    const makeLines = (h1, h2) => [
      'header 1',
      h1,
      ...Array.from({ length: 11 }, (_, i) => `medio ${i + 3}`),
      h2,
      'footer 15',
      'footer 16',
    ].join('\n') + '\n';

    ctx.git(['init']);
    ctx.git(['config', 'user.name', 'Test']);
    ctx.git(['config', 'user.email', 'test@example.com']);
    fs.writeFileSync(file, makeLines('hunk1 original', 'hunk2 original'), 'utf8');
    ctx.git(['add', 'hunks.txt']);
    ctx.git(['commit', '-m', 'init']);
    fs.writeFileSync(file, makeLines('hunk1 NUEVO_UNO', 'hunk2 NUEVO_DOS'), 'utf8');

    await ctx.launch();

    const branch = await ctx.until(`[...document.querySelectorAll('.statusbar-item')].map(e => e.innerText.trim()).find(t => /^(master|main)\\b/.test(t))`, 15000);
    assert(branch, 'Git no detecto la rama del repositorio');

    const scmClicked = await ctx.click(`document.querySelector('.activitybar a.action-label[aria-label*="Source Control"]')`, 6000);
    if (!scmClicked) await ctx.key('G', 'KeyG', 71, 10);
    await ctx.sleep(500);

    const rowClicked = await ctx.click(`[...document.querySelectorAll('.scm-view .monaco-list-row, .pane-body .monaco-list-row')].find(r => /hunks\\.txt/.test(r.innerText) && r.getBoundingClientRect().width > 0)`, 12000);
    if (!rowClicked) throw new Error('No se encontro hunks.txt en Cambios de Git');

    const modLinesExpr = `document.querySelector('.monaco-diff-editor .editor.modified .lines-content > .view-lines')`;
    const diffReady = await ctx.until(`(() => {
      const t = (${modLinesExpr})?.textContent || '';
      return /NUEVO_UNO/.test(t) && /NUEVO_DOS/.test(t);
    })()`, 12000);
    if (!diffReady) throw new Error('El diff no mostro ambos fragmentos');

    // Preparar primer fragmento
    const c1 = await ctx.click(`(() => {
      const m = ${modLinesExpr};
      return m && [...m.querySelectorAll('.view-line')].find(l => /NUEVO_UNO/.test(l.textContent || ''));
    })()`, 5000);
    if (!c1) throw new Error('No se pudo enfocar el fragmento 1');
    await ctx.sleep(200);
    await ctx.runCommand('Git: Stage Selected Ranges', '^Git: Stage Selected Ranges');
    await ctx.sleep(1200);

    const cachedAfter1 = ctx.git(['diff', '--cached']).stdout;
    ctx.note(`cached tras hunk 1: tiene_uno=${cachedAfter1.includes('NUEVO_UNO')}, tiene_dos=${cachedAfter1.includes('NUEVO_DOS')}`);
    assert(cachedAfter1.includes('NUEVO_UNO'), `Primer fragmento no quedo staged. git diff --cached:\n${cachedAfter1}`);
    assert(!cachedAfter1.includes('NUEVO_DOS'), `Se preparo tambien el segundo fragmento al preparar solo el primero`);

    // Esperar hasta 5s a ver si el editor diff refresca el panel original (~) tras preparar hunk 1
    const diffRefreshed = await ctx.until(`(() => {
      const orig = document.querySelector('.monaco-diff-editor .editor.original .lines-content > .view-lines')?.textContent || '';
      return /NUEVO_UNO/.test(orig);
    })()`, 5000, 250);
    ctx.note(`diff original (~) refresco hunk 1 en 5s: ${diffRefreshed}`);

    // Preparar segundo fragmento
    const c2 = await ctx.click(`(() => {
      const m = ${modLinesExpr};
      return m && [...m.querySelectorAll('.view-line')].find(l => /NUEVO_DOS/.test(l.textContent || ''));
    })()`, 5000);
    if (!c2) throw new Error('No se pudo enfocar el fragmento 2');
    await ctx.sleep(200);
    await ctx.runCommand('Git: Stage Selected Ranges', '^Git: Stage Selected Ranges');
    await ctx.sleep(1500);
    await ctx.snap('shot.png');

    const cachedAfter2 = ctx.git(['diff', '--cached']).stdout;
    ctx.note(`cached tras hunk 2: tiene_uno=${cachedAfter2.includes('NUEVO_UNO')}, tiene_dos=${cachedAfter2.includes('NUEVO_DOS')}`);
    assert(
      cachedAfter2.includes('NUEVO_UNO') && cachedAfter2.includes('NUEVO_DOS'),
      `git diff --cached no contiene ambos fragmentos tras preparar el segundo.\n${cachedAfter2}`
    );
  },
};

export const gitScenarios = [diffExternalChange, stageTwoHunks];
