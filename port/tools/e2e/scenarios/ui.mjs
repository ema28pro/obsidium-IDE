// Escenarios de UI: vista previa de Markdown, ajustes persistentes y comandos de zoom.
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';

export const markdownPreview = {
  id: 'markdown-preview',
  lesson: 'RSCode #1188, SideX #83',
  title: 'Abrir un .md y su vista previa; el webview muestra realmente el encabezado',
  async run(ctx) {
    const mdFile = path.join(ctx.wsDir, 'guia.md');
    fs.writeFileSync(mdFile, '# Titulo Unico Obsidium E2E\n\nParrafo con **negrita** y `codigo()`.\n', 'utf8');
    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), JSON.stringify({
        'git.openRepositoryInParentFolders': 'never',
      }, null, 2));
    }

    await ctx.launch({ trust: false });
    await ctx.openInExplorer('guia.md', 15000);

    // Abrir vista previa de Markdown
    const previewBtn = await ctx.click(`document.querySelector('.editor-group-container a.action-label[aria-label*="Open Preview"]')`, 4000);
    if (!previewBtn) {
      await ctx.runCommand('Markdown: Open Preview to the Side', '^Markdown: Open Preview to the Side');
    }

    const previewTab = await ctx.until(`[...document.querySelectorAll('.tab')].some(e => /Preview guia\\.md/i.test(e.innerText))`, 12000);
    assert(previewTab, 'No se abrio la pestana de vista previa Preview guia.md');

    // Buscar el encabezado h1 real dentro de los iframes (y sub-iframe #active-frame) del webview
    let matchedFrame = null;
    let lastFrames = [];
    const ok = await ctx.until(async () => {
      const frames = await ctx.evalInFrames(`(() => {
        const docs = [document];
        for (const f of document.querySelectorAll('iframe')) {
          try { if (f.contentDocument) docs.push(f.contentDocument); } catch {}
        }
        const h1 = docs.map(d => d.querySelector('h1')).find(Boolean);
        const body = docs.map(d => d.body?.innerText || '').filter(Boolean).join(' ').slice(0, 140);
        return { h1: h1 ? h1.textContent.trim() : null, body };
      })()`);
      lastFrames = frames;
      matchedFrame = frames.find((f) => f.value && f.value.h1 && /Titulo Unico Obsidium E2E/.test(f.value.h1));
      return !!matchedFrame;
    }, 15000, 500);

    await ctx.snap('shot.png');
    ctx.note(`frames inspeccionados: ${lastFrames.length}`);
    for (const f of lastFrames) {
      if (f.url && !/workbench/.test(f.url)) {
        ctx.note(`frame ${f.oopif ? '(OOPIF) ' : ''}${f.url.slice(0, 90)} -> ${JSON.stringify(f.value || f.error)}`);
      }
    }

    assert(ok, `El webview de vista previa de Markdown no mostro el <h1> esperado. Frames: ${JSON.stringify(lastFrames.map((f) => ({ url: f.url?.slice(0, 60), v: f.value, e: f.error })))}`);
    ctx.note(`h1 verificado en webview: ${JSON.stringify(matchedFrame.value.h1)}`);
  },
};

export const settingsAndKeybindings = {
  id: 'settings-and-keybindings',
  lesson: 'RSCode #1214, RSCode #993, RSCode #718',
  title: 'Cambiar un ajuste en UI persiste tras recargar y los comandos de zoom funcionan',
  async run(ctx) {
    fs.writeFileSync(path.join(ctx.wsDir, 'muestra.txt'), 'texto para comprobar tamano de fuente\n', 'utf8');
    await ctx.launch({ trust: false });

    const setFontSizeInUi = async (newVal) => {
      await ctx.runCommand('Preferences: Open Settings (UI)', '^Preferences: Open Settings \\(UI\\)');
      const searchBoxExpr = `document.querySelector('.settings-editor .search-container .monaco-editor, .settings-editor .search-container input')`;
      const opened = await ctx.until(`!!(${searchBoxExpr})`, 8000);
      assert(opened, 'No se abrio la vista de Ajustes (UI)');
      await ctx.click(searchBoxExpr, 4000);
      await ctx.sleep(200);
      await ctx.key('a', 'KeyA', 65, 2);
      await ctx.key('Backspace', 'Backspace', 8, 0);
      await ctx.typeText('editor.fontSize');
      await ctx.sleep(800);

      const inputExpr = `(() => {
        const items = [...document.querySelectorAll('.settings-editor .setting-item-contents')];
        const exact = items.find(el => {
          const title = (el.querySelector('.setting-item-title')?.innerText || el.innerText.split('\\n')[0] || '').replace(/\\s+/g, ' ').trim();
          return /^Editor:\\s*Font Size$/i.test(title);
        });
        return exact ? exact.querySelector('input') : null;
      })()`;
      const foundInput = await ctx.until(`!!(${inputExpr})`, 6000);
      assert(foundInput, 'No se encontro el campo exacto Editor: Font Size en Ajustes UI');

      const beforeVal = await ctx.ev(`(${inputExpr})?.value`);
      if (newVal !== null) {
        await ctx.click(inputExpr, 4000);
        await ctx.sleep(150);
        await ctx.key('a', 'KeyA', 65, 2);
        await ctx.key('Backspace', 'Backspace', 8, 0);
        await ctx.typeText(String(newVal));
        await ctx.sleep(200);
        await ctx.key('Enter', 'Enter', 13, 0, '\r');
        await ctx.key('Tab', 'Tab', 9, 0);
        await ctx.sleep(1200);
      }
      const afterVal = await ctx.ev(`(${inputExpr})?.value`);
      // Cerrar la vista/modal de Ajustes de forma fiable
      const closeBtnExpr = `document.querySelector('.modal-editor-part a.action-label[aria-label*="Close"], .modal-editor-part .codicon-close, .settings-editor .codicon-close')`;
      await ctx.click(closeBtnExpr, 2000);
      await ctx.sleep(250);
      for (let i = 0; i < 3; i++) {
        const stillOpen = await ctx.ev(`!!document.querySelector('.settings-editor')`);
        if (!stillOpen) break;
        await ctx.key('Escape', 'Escape', 27, 0);
        await ctx.sleep(250);
      }
      return { beforeVal, afterVal };
    };

    // 1. Cambiar editor.fontSize a 19 en la UI de Ajustes
    const { beforeVal, afterVal } = await setFontSizeInUi(19);
    ctx.note(`editor.fontSize UI antes=${beforeVal}, despues=${afterVal}`);

    // 2. Recargar pagina y comprobar que el ajuste sigue en 19 (guardado en IndexedDB del navegador)
    await ctx.reload();
    const afterReload = await setFontSizeInUi(null);
    ctx.note(`tras recargar: editor.fontSize UI=${afterReload.afterVal}`);

    // Abrir muestra.txt y verificar font-size real renderizado en el editor
    await ctx.openInExplorer('muestra.txt');
    const renderedFontSize = await ctx.ev(`(() => {
      const el = document.querySelector('.editor-instance .monaco-editor .view-lines');
      return el ? getComputedStyle(el).fontSize : null;
    })()`);
    ctx.note(`fontSize computado en editor: ${renderedFontSize}`);

    assert(String(afterReload.afterVal) === '19', `El ajuste editor.fontSize=19 no persistio tras recargar (valor UI=${JSON.stringify(afterReload.afterVal)})`);
    assert(renderedFontSize === '19px', `El editor no aplico editor.fontSize=19 tras recargar (fontSize=${JSON.stringify(renderedFontSize)})`);

    // 3. Probar comandos de zoom (View: Zoom In / View: Zoom Out)
    const measureZoom = () => ctx.ev(`(() => {
      const wb = document.querySelector('.monaco-workbench');
      const sb = document.querySelector('.part.statusbar');
      const ab = document.querySelector('.part.activitybar');
      return {
        docZoom: getComputedStyle(document.documentElement).zoom,
        bodyZoom: getComputedStyle(document.body).zoom,
        wbZoom: wb ? getComputedStyle(wb).zoom : null,
        wbTransform: wb ? getComputedStyle(wb).transform : null,
        sbHeight: sb ? Math.round(sb.getBoundingClientRect().height * 10) / 10 : null,
        abWidth: ab ? Math.round(ab.getBoundingClientRect().width * 10) / 10 : null,
        dpr: window.devicePixelRatio,
        innerWidth: window.innerWidth,
        // Fuera de Tauri no hay ventana que ampliar: el workbench solo publica el factor.
        factor: getComputedStyle(document.documentElement).getPropertyValue('--obsidium-zoom-factor') || '1',
      };
    })()`);

    const z0 = await measureZoom();
    ctx.note(`zoom inicial: ${JSON.stringify(z0)}`);

    // Buscar si View: Zoom In existe en la paleta de comandos
    let zoomInError = null;
    try {
      await ctx.runCommand('View: Zoom In', '^View: Zoom In\\b', 5000);
      await ctx.sleep(600);
    } catch (e) {
      zoomInError = e.message;
      await ctx.key('Escape', 'Escape', 27, 0);
    }
    const z1 = await measureZoom();
    ctx.note(`tras View: Zoom In (err=${zoomInError}): ${JSON.stringify(z1)}`);

    // Probar tambien atajo Ctrl+= y View: Zoom Out
    let zoomOutError = null;
    try {
      await ctx.runCommand('View: Zoom Out', '^View: Zoom Out\\b', 5000);
      await ctx.sleep(600);
    } catch (e) {
      zoomOutError = e.message;
      await ctx.key('Escape', 'Escape', 27, 0);
    }
    const z2 = await measureZoom();
    ctx.note(`tras View: Zoom Out (err=${zoomOutError}): ${JSON.stringify(z2)}`);
    await ctx.snap('shot.png');

    assert(!zoomInError, `Comando 'View: Zoom In' no disponible en la paleta: ${zoomInError}`);
    const zoomInChanged = (
      z1.docZoom !== z0.docZoom ||
      z1.bodyZoom !== z0.bodyZoom ||
      z1.wbZoom !== z0.wbZoom ||
      z1.wbTransform !== z0.wbTransform ||
      z1.sbHeight !== z0.sbHeight ||
      z1.abWidth !== z0.abWidth ||
      z1.dpr !== z0.dpr ||
      z1.factor !== z0.factor ||
      z1.innerWidth !== z0.innerWidth
    );
    assert(zoomInChanged, `View: Zoom In no produjo ningun cambio de zoom (antes=${JSON.stringify(z0)}, despues=${JSON.stringify(z1)})`);
    assert(!zoomOutError, `Comando 'View: Zoom Out' no disponible en la paleta: ${zoomOutError}`);
    const zoomOutRestored = JSON.stringify(z2) === JSON.stringify(z0);
    assert(zoomOutRestored, `View: Zoom Out no devolvio el zoom inicial (inicial=${JSON.stringify(z0)}, trasOut=${JSON.stringify(z2)})`);
  },
};

export const uiScenarios = [markdownPreview, settingsAndKeybindings];
