// Escenarios de archivos y busqueda: operaciones en el Explorador y buscar/reemplazar en archivos.
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';

export const fileOps = {
  id: 'file-ops',
  lesson: 'Zed #36241, Terax #407, Terax #209',
  title: 'Crear, renombrar y borrar archivos/carpetas con contenido en Explorador y ver carpeta externa',
  async run(ctx) {
    fs.writeFileSync(path.join(ctx.wsDir, 'seed.txt'), 'semilla\n', 'utf8');
    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), JSON.stringify({
        'explorer.confirmDelete': false,
        'explorer.compactFolders': false,
        'git.openRepositoryInParentFolders': 'never',
      }, null, 2));
    }

    await ctx.launch({ trust: false });

    const rowExpr = (name) => {
      const reSafe = name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      return `[...document.querySelectorAll('.explorer-folders-view .monaco-list-row')].find(r => new RegExp('^\\\\s*' + ${JSON.stringify(reSafe)} + '\\\\s*$', 'i').test(r.innerText.split('\\n')[0].trim()))`;
    };

    const hoverExplorerHeader = async () => {
      const pos = await ctx.ev(`(() => {
        const h = document.querySelector('.explorer-viewlet .pane-header');
        if (!h) return null;
        const b = h.getBoundingClientRect();
        return [b.x + b.width / 2, b.y + b.height / 2];
      })()`);
      if (pos) await ctx.cdp('Input.dispatchMouseEvent', { type: 'mouseMoved', x: pos[0], y: pos[1] });
      await ctx.sleep(200);
    };

    const confirmDeleteIfPrompted = async () => {
      await ctx.sleep(350);
      await ctx.click(`[...document.querySelectorAll('.monaco-dialog-box .monaco-button, .monaco-dialog-box a.monaco-text-button')].find(b => /Delete|Recycle Bin|Trash/i.test(b.textContent.trim()))`, 1200);
    };

    // Esperar a que seed.txt aparezca en el Explorador
    const seedVisible = await ctx.until(`!!(${rowExpr('seed.txt')})`, 10000);
    assert(seedVisible, 'El Explorador no mostro seed.txt');

    // 1. Crear archivo creado.txt en el Explorador
    await ctx.click(rowExpr('seed.txt'), 4000);
    await hoverExplorerHeader();
    const newFileBtn = await ctx.click(`document.querySelector('.explorer-viewlet a.action-label[aria-label*="New File"]')`, 4000);
    assert(newFileBtn, 'No se encontro el boton New File en el Explorador');
    await ctx.until(`!!document.querySelector('.explorer-folders-view input')`, 4000);
    await ctx.typeText('creado.txt');
    await ctx.key('Enter', 'Enter', 13, 0, '\r');
    const createdPath = path.join(ctx.wsDir, 'creado.txt');
    const createdOk = await ctx.until(() => fs.existsSync(createdPath), 6000, 150);
    ctx.note(`crear archivo creado.txt: ${createdOk}`);
    assert(createdOk, 'creado.txt no se creo en disco desde el Explorador');

    // 2. Renombrar creado.txt -> renombrado.txt
    // Al crear un archivo el editor lo abre y toma el foco: esperar a que acabe antes de volver al arbol.
    assert(await ctx.until(`!!document.querySelector('.editor-instance .monaco-editor.focused')`, 6000), 'creado.txt no se abrio en el editor');
    await ctx.click(rowExpr('creado.txt'), 5000);
    await ctx.sleep(200);
    await ctx.key('F2', 'F2', 113, 0);
    const renameInp = await ctx.until(`!!document.querySelector('.explorer-folders-view input')`, 4000);
    assert(renameInp, 'F2 no abrio la caja de renombrado para creado.txt');
    await ctx.key('a', 'KeyA', 65, 2);
    await ctx.typeText('renombrado.txt');
    await ctx.key('Enter', 'Enter', 13, 0, '\r');
    const renamedPath = path.join(ctx.wsDir, 'renombrado.txt');
    const renamedOk = await ctx.until(() => fs.existsSync(renamedPath) && !fs.existsSync(createdPath), 6000, 150);
    ctx.note(`renombrar archivo -> renombrado.txt: ${renamedOk}`);
    assert(renamedOk, 'No se renombro creado.txt a renombrado.txt en disco');

    // 3. Crear carpeta carpetaA en el Explorador y llenarla con archivos anidados
    await ctx.click(rowExpr('seed.txt'), 4000);
    await hoverExplorerHeader();
    const newFolderBtn = await ctx.click(`document.querySelector('.explorer-viewlet a.action-label[aria-label*="New Folder"]')`, 4000);
    assert(newFolderBtn, 'No se encontro el boton New Folder en el Explorador');
    await ctx.until(`!!document.querySelector('.explorer-folders-view input')`, 4000);
    await ctx.typeText('carpetaA');
    await ctx.key('Enter', 'Enter', 13, 0, '\r');
    const folderA = path.join(ctx.wsDir, 'carpetaA');
    const folderAOk = await ctx.until(() => fs.existsSync(folderA) && fs.statSync(folderA).isDirectory(), 6000, 150);
    ctx.note(`crear carpeta carpetaA: ${folderAOk}`);
    assert(folderAOk, 'carpetaA no se creo en disco desde el Explorador');

    // Meter contenido anidado dentro de carpetaA para probar renombrar y borrar carpeta no vacia
    fs.mkdirSync(path.join(folderA, 'sub'), { recursive: true });
    fs.writeFileSync(path.join(folderA, 'adentro.txt'), 'contenido 1\n', 'utf8');
    fs.writeFileSync(path.join(folderA, 'sub', 'deep.txt'), 'contenido 2\n', 'utf8');
    await ctx.sleep(600);

    // 4. Renombrar carpeta con contenido carpetaA -> carpetaB
    await ctx.click(rowExpr('carpetaA'), 5000);
    await ctx.sleep(200);
    await ctx.key('F2', 'F2', 113, 0);
    const renameDirInp = await ctx.until(`!!document.querySelector('.explorer-folders-view input')`, 4000);
    assert(renameDirInp, 'F2 no abrio la caja de renombrado para carpetaA');
    await ctx.key('a', 'KeyA', 65, 2);
    await ctx.typeText('carpetaB');
    await ctx.key('Enter', 'Enter', 13, 0, '\r');
    const folderB = path.join(ctx.wsDir, 'carpetaB');
    const renameDirOk = await ctx.until(
      () => fs.existsSync(path.join(folderB, 'sub', 'deep.txt')) && !fs.existsSync(folderA),
      6000,
      150,
    );
    ctx.note(`renombrar carpeta con contenido carpetaA -> carpetaB: ${renameDirOk}`);
    assert(renameDirOk, 'No se renombro la carpeta con contenido carpetaA a carpetaB');

    // 5. Borrar archivo renombrado.txt en el Explorador
    await ctx.click(rowExpr('renombrado.txt'), 5000);
    await ctx.sleep(200);
    await ctx.key('Delete', 'Delete', 46, 0);
    await confirmDeleteIfPrompted();
    const delFileOk = await ctx.until(() => !fs.existsSync(renamedPath), 6000, 150);
    ctx.note(`borrar archivo renombrado.txt: ${delFileOk}`);
    assert(delFileOk, 'No se borro renombrado.txt desde el Explorador');

    // 6. Borrar carpeta con contenido carpetaB en el Explorador
    await ctx.click(rowExpr('carpetaB'), 5000);
    await ctx.sleep(200);
    await ctx.key('Delete', 'Delete', 46, 0);
    await confirmDeleteIfPrompted();
    const delDirOk = await ctx.until(() => !fs.existsSync(folderB), 6000, 150);
    ctx.note(`borrar carpeta con contenido carpetaB: ${delDirOk}`);
    assert(delDirOk, 'No se borro la carpeta con contenido carpetaB desde el Explorador');

    // 7. Crear carpeta desde fuera con archivos anidados y comprobar que aparece sola en el Explorador
    const extNested = path.join(ctx.wsDir, 'externa', 'nivel1');
    fs.mkdirSync(extNested, { recursive: true });
    fs.writeFileSync(path.join(extNested, 'oculto.txt'), 'creado por agente externo\n', 'utf8');

    const extFolderVisible = await ctx.until(`!!(${rowExpr('externa')})`, 10000, 200);
    ctx.note(`carpeta externa visible automaticamente: ${extFolderVisible}`);
    assert(extFolderVisible, 'La carpeta creada desde fuera (externa) no aparecio en el Explorador');

    // Expandir externa -> nivel1 y verificar oculto.txt
    await ctx.click(rowExpr('externa'), 4000);
    const nivel1Visible = await ctx.until(`!!(${rowExpr('nivel1')})`, 6000, 150);
    if (nivel1Visible) await ctx.click(rowExpr('nivel1'), 4000);
    const ocultoVisible = await ctx.until(`!!(${rowExpr('oculto.txt')})`, 6000, 150);
    await ctx.snap('shot.png');
    ctx.note(`anidados visibles: nivel1=${nivel1Visible}, oculto.txt=${ocultoVisible}`);
    assert(nivel1Visible && ocultoVisible, `No aparecieron los archivos anidados de la carpeta externa (nivel1=${nivel1Visible}, oculto=${ocultoVisible})`);
  },
};

export const findInFiles = {
  id: 'find-in-files',
  lesson: 'RSCode #1459/#1457, Zed #18416/#20559',
  title: 'Buscar y reemplazar en archivos + ruta con otra mayuscula de unidad (C: vs c:) sin romper busqueda ni Git',
  async run(ctx) {
    const fA = path.join(ctx.wsDir, 'a.txt');
    const subDir = path.join(ctx.wsDir, 'sub');
    const fB = path.join(subDir, 'b.txt');
    fs.mkdirSync(subDir, { recursive: true });
    fs.writeFileSync(fA, 'hola VIEJO_TOKEN uno\nsegunda linea\n', 'utf8');
    fs.writeFileSync(fB, 'otra linea con VIEJO_TOKEN dos\n', 'utf8');

    ctx.git(['init']);
    ctx.git(['config', 'user.name', 'Test']);
    ctx.git(['config', 'user.email', 'test@example.com']);
    ctx.git(['add', '.']);
    ctx.git(['commit', '-m', 'init']);

    // Abrir pasando letra de unidad en minuscula al servidor y cambiando a mayuscula en la URL (C: vs c:)
    const lowerDriveWs = ctx.wsDir.replace(/^([A-Z]):/, (_, d) => `${d.toLowerCase()}:`);
    const openedUrl = await ctx.launch({
      folderArg: lowerDriveWs,
      trust: true,
      urlTransform: (u) => u.replace(/folder=\/([a-z])(%3A|:)/i, (_, d, sep) => `folder=/${d.toUpperCase()}${sep}`),
    });
    ctx.note(`URL abierta (unidad en mayuscula): ${openedUrl.replace(/tkn=\w+/, 'tkn=***')}`);

    // 1. Verificar que Git detecto el repositorio a pesar de C: vs c:
    const branch = await ctx.until(`[...document.querySelectorAll('.statusbar-item')].map(e => e.innerText.trim()).find(t => /^(master|main)\\b/.test(t))`, 15000);
    ctx.note(`rama Git detectada con unidad mayuscula: ${branch}`);
    assert(branch, 'Git no detecto el repositorio al abrir con otra mayuscula de unidad (C: vs c:)');

    // 2. Abrir vista de Busqueda y buscar VIEJO_TOKEN
    const searchAct = await ctx.click(`document.querySelector('.activitybar a.action-label[aria-label*="Search"]')`, 5000);
    if (!searchAct) await ctx.key('F', 'KeyF', 70, 10);
    const searchInputExpr = `document.querySelector('.search-view .search-container textarea')`;
    const searchClicked = await ctx.click(searchInputExpr, 8000);
    assert(searchClicked, 'No aparecio el campo de busqueda en archivos');
    await ctx.sleep(200);
    await ctx.typeText('VIEJO_TOKEN');
    await ctx.key('Enter', 'Enter', 13, 0, '\r');

    const resultsOk = await ctx.until(`(() => {
      const msg = document.querySelector('.search-view .messages')?.innerText || '';
      const rows = [...document.querySelectorAll('.search-view .monaco-list-row')].map(r => r.innerText).join(' ');
      return /2 results/i.test(msg) || (/a\\.txt/.test(rows) && /b\\.txt/.test(rows));
    })()`, 12000);
    const searchMsg = await ctx.ev(`document.querySelector('.search-view .messages')?.innerText?.trim() || ''`);
    const searchRows = await ctx.ev(`[...document.querySelectorAll('.search-view .monaco-list-row')].map(r => r.innerText.replace(/\\s+/g, ' ').trim()).slice(0, 10)`);
    ctx.note(`busqueda: msg=${JSON.stringify(searchMsg)} rows=${JSON.stringify(searchRows)}`);
    assert(resultsOk, `La busqueda en archivos no encontro las 2 coincidencias con unidad C: (msg=${JSON.stringify(searchMsg)}, rows=${JSON.stringify(searchRows)})`);

    // 3. Abrir campo Replace y ejecutar Replace All
    const replaceAlreadyVisible = await ctx.ev(`(() => {
      const t = document.querySelector('.search-view .replace-container textarea');
      return !!(t && t.getBoundingClientRect().height > 0);
    })()`);
    if (!replaceAlreadyVisible) {
      await ctx.click(`document.querySelector('.search-view .toggle-replace-button')`, 4000);
    }
    const replaceClicked = await ctx.click(`document.querySelector('.search-view .replace-container textarea')`, 5000);
    assert(replaceClicked, 'No se pudo abrir el campo de reemplazo');
    await ctx.sleep(150);
    await ctx.typeText('NUEVO_VALOR');
    await ctx.sleep(300);

    const replaceAllClicked = await ctx.click(`document.querySelector('.search-view [aria-label*="Replace All"], .search-view .codicon-replace-all')`, 5000);
    assert(replaceAllClicked, 'No se encontro el boton Replace All');
    await ctx.sleep(400);

    // Confirmar el dialogo "Replace 2 occurrences across 2 files"
    await ctx.click(`[...document.querySelectorAll('.monaco-dialog-box .monaco-button, .monaco-dialog-box a.monaco-text-button')].find(b => /^Replace$/i.test(b.textContent.trim()))`, 4000);

    const replacedOnDisk = await ctx.until(
      () => fs.readFileSync(fA, 'utf8').includes('NUEVO_VALOR') && fs.readFileSync(fB, 'utf8').includes('NUEVO_VALOR'),
      10000,
      200,
    );
    await ctx.sleep(600);
    await ctx.snap('shot.png');

    const diskA = fs.readFileSync(fA, 'utf8');
    const diskB = fs.readFileSync(fB, 'utf8');
    const gitStatus = ctx.git(['status', '--porcelain']).stdout.trim();
    ctx.note(`a.txt=${JSON.stringify(diskA)}, sub/b.txt=${JSON.stringify(diskB)}, git status=${JSON.stringify(gitStatus)}`);

    assert(replacedOnDisk, `Replace All no actualizo ambos archivos en disco: a.txt=${JSON.stringify(diskA)}, b.txt=${JSON.stringify(diskB)}`);
    assert(diskA === 'hola NUEVO_VALOR uno\nsegunda linea\n', `Bytes inesperados en a.txt: ${JSON.stringify(diskA)}`);
    assert(diskB === 'otra linea con NUEVO_VALOR dos\n', `Bytes inesperados en sub/b.txt: ${JSON.stringify(diskB)}`);
  },
};

export const filesSearchScenarios = [fileOps, findInFiles];
