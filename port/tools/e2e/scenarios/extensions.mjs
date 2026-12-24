// Escenario de extensiones: instalar, desinstalar, recargar y revisar carpeta tras reiniciar servidor.
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';

export const extensionUninstall = {
  id: 'extension-uninstall',
  lesson: 'SideX #58/#16/#98, Zed #18153, RSCode #734',
  title: 'Instalar y desinstalar mechatroner.rainbow-csv; comprobar lista y carpeta en disco',
  async run(ctx) {
    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), JSON.stringify({
        'git.openRepositoryInParentFolders': 'never',
      }, null, 2));
    }
    await ctx.launch({ trust: false });

    const extDir = path.join(ctx.dataDir, 'extensions');
    const findRainbowFolders = () => {
      if (!fs.existsSync(extDir)) return [];
      return fs.readdirSync(extDir).filter((n) => /rainbow/i.test(n));
    };

    const openExtensionsAndSearch = async (query) => {
      const alreadyVisible = await ctx.ev(`(() => {
        const e = document.querySelector('.extensions-viewlet .monaco-editor');
        return !!(e && e.getBoundingClientRect().width > 0);
      })()`);
      if (!alreadyVisible) {
        const act = await ctx.click(`document.querySelector('.activitybar a.action-label[aria-label*="Extensions"]')`, 5000);
        if (!act) await ctx.key('X', 'KeyX', 88, 10);
      }
      await ctx.until(`(() => {
        const e = document.querySelector('.extensions-viewlet .monaco-editor');
        return !!(e && e.getBoundingClientRect().width > 0);
      })()`, 6000);
      await ctx.click(`document.querySelector('.extensions-viewlet .monaco-editor')`, 4000);
      await ctx.sleep(150);
      await ctx.key('a', 'KeyA', 65, 2);
      await ctx.key('Backspace', 'Backspace', 8, 0);
      await ctx.sleep(100);
      if (query) await ctx.typeText(query);
    };

    // 1. Buscar e instalar mechatroner.rainbow-csv
    await openExtensionsAndSearch('mechatroner.rainbow-csv');
    const foundInStore = await ctx.until(`[...document.querySelectorAll('.extension-list-item')].some(e => /rainbow/i.test(e.innerText))`, 15000);
    assert(foundInStore, 'No aparecio mechatroner.rainbow-csv en la vista de Extensiones');
    // La lista se reordena al llegar los resultados y el clic caia en otra fila: se instala desde la ficha.
    await ctx.sleep(2000);
    await ctx.click(`[...document.querySelectorAll('.extension-list-item')].find(e => e.querySelector('.name')?.textContent === 'Rainbow CSV')`, 5000);
    const installClicked = await ctx.click(`[...document.querySelectorAll('.extension-editor a.action-label')].find(e => e.textContent.trim() === 'Install' && e.getBoundingClientRect().width > 0)`, 8000);
    assert(installClicked, 'No se encontro el boton Install para rainbow-csv');
    await ctx.sleep(1200);

    // Aceptar posibles dialogos de confianza (publicador y/o workspace) mientras instala
    const installedOnDisk = await ctx.until(async () => {
      if (findRainbowFolders().length > 0) return true;
      await ctx.click(`[...document.querySelectorAll('.monaco-dialog-box .monaco-button, .monaco-dialog-box a.monaco-text-button')].find(e => /^Trust/i.test(e.textContent.trim()) && e.getBoundingClientRect().width > 0)`, 200);
      return findRainbowFolders().length > 0;
    }, 20000, 350);
    const foldersInstalled = findRainbowFolders();
    ctx.note(`instalada en disco: ${JSON.stringify(foldersInstalled)}`);
    assert(installedOnDisk, 'La extension rainbow-csv no se instalo en data/extensions');
    await ctx.sleep(800);

    // 2. Abrir ficha de la extension y pulsar Uninstall
    await ctx.click(`[...document.querySelectorAll('.extension-list-item')].find(e => /rainbow/i.test(e.innerText))`, 5000);
    const uninstallBtnExpr = `[...document.querySelectorAll('.extension-editor a.action-label, .extension-editor .monaco-button')].find(e => /^Uninstall$/i.test(e.textContent.trim()) && e.getBoundingClientRect().width > 0)`;
    const uninstallClicked = await ctx.click(uninstallBtnExpr, 10000);
    assert(uninstallClicked, 'No aparecio el boton Uninstall en la ficha de rainbow-csv');
    await ctx.sleep(1400);

    const noticesAfterUninstall = await ctx.ev(`(() => {
      const nodes = [...document.querySelectorAll('.notifications-toasts, .notification-list-item')];
      return nodes.map(n => n.innerText.replace(/\\s+/g, ' ').trim()).filter(Boolean).join(' | ');
    })()`);
    if (noticesAfterUninstall) ctx.note(`avisos al desinstalar: ${noticesAfterUninstall}`);
    ctx.note(`carpetas en disco antes de recargar: ${JSON.stringify(findRainbowFolders())}`);

    // 3. Recargar pagina y comprobar que ya no esta listada en @installed
    await ctx.reload();
    await openExtensionsAndSearch('@installed');
    await ctx.sleep(2000);
    await ctx.snap('shot.png');

    const installedList = await ctx.ev(`[...document.querySelectorAll('.extensions-viewlet .extension-list-item')].map(e => e.innerText.replace(/\\s+/g, ' ').trim())`);
    ctx.note(`lista @installed tras recargar: ${JSON.stringify(installedList)}`);
    const stillListed = installedList.some((t) => /rainbow/i.test(t));

    // 4. Reiniciar servidor y reportar si queda carpeta en disco
    const beforeRestart = findRainbowFolders();
    const obsoleteBefore = fs.existsSync(path.join(extDir, '.obsolete'))
      ? fs.readFileSync(path.join(extDir, '.obsolete'), 'utf8')
      : null;
    await ctx.stopServer();
    await ctx.startServer();
    await ctx.sleep(1500);
    const afterRestart = findRainbowFolders();
    const obsoleteAfter = fs.existsSync(path.join(extDir, '.obsolete'))
      ? fs.readFileSync(path.join(extDir, '.obsolete'), 'utf8')
      : null;
    ctx.note(`carpetas antes de reiniciar servidor: ${JSON.stringify(beforeRestart)}, .obsolete=${JSON.stringify(obsoleteBefore)}`);
    ctx.note(`carpetas despues de reiniciar servidor: ${JSON.stringify(afterRestart)}, .obsolete=${JSON.stringify(obsoleteAfter)}`);

    assert(!stillListed, `mechatroner.rainbow-csv sigue listada en @installed tras desinstalar y recargar: ${JSON.stringify(installedList)}`);
  },
};

export const extensionScenarios = [extensionUninstall];
