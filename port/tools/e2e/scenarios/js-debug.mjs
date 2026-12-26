// Depurador de JavaScript: no viene incluido, se ofrece al abrir un archivo. Lo descarga de Open VSX, asi que necesita red.
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';

export const jsDebug = {
  id: 'js-debug',
  lesson: 'Antigravity trae el depurador de JavaScript y Obsidium no lo ofrecia',
  title: 'Al abrir JavaScript se ofrece el depurador, se instala y para en un punto de parada',
  async run(ctx) {
    fs.writeFileSync(path.join(ctx.wsDir, 'app.js'), 'const suma = 20 + 22;\nconsole.log("total", suma);\n');
    await ctx.launch();
    await ctx.openInExplorer('app.js');

    const toast = `[...document.querySelectorAll('.notification-toast')].find(e => /JavaScript Debugger/.test(e.innerText))`;
    assert(await ctx.until(`!!(${toast})`, 15000), 'No se ofrecio el depurador de JavaScript');
    ctx.note(await ctx.ev(`(${toast}).innerText.replace(/\\s+/g, ' ')`));
    await ctx.snap('aviso.png');
    await ctx.click(`[...(${toast}).querySelectorAll('.monaco-button')].find(b => /^Install/.test(b.innerText.trim()))`, 3000);
    const extensions = path.join(ctx.dataDir, 'extensions');
    const installed = () => fs.existsSync(extensions) && fs.readdirSync(extensions).some(n => /^ms-vscode\.js-debug-/.test(n));
    assert(await ctx.until(async () => {
      // La primera extension de cada editor pide confirmar que se confia en el.
      await ctx.click(`[...document.querySelectorAll('.monaco-dialog-box .monaco-button')].find(b => /^Trust/.test(b.innerText.trim()))`, 200);
      return installed();
    }, 20000), 'El depurador no se instalo');

    // Al instalar se abre la pagina de la extension encima del archivo.
    await ctx.click(`[...document.querySelectorAll('.tab')].find(t => /app\\.js/.test(t.innerText))`, 3000);
    await ctx.click(`[...document.querySelectorAll('.monaco-editor .view-line')].find(l => /console/.test(l.textContent))`, 3000);
    // F9 no hace nada hasta que la extension recien instalada queda activa.
    assert(await ctx.until(async () => {
      await ctx.key('F9', 'F9', 120);
      return ctx.until(`!!document.querySelector('.codicon-debug-breakpoint, .codicon-debug-breakpoint-unverified')`, 1000);
    }, 10000), 'No se puso el punto de parada');
    await ctx.key('F5', 'F5', 116);
    const stopped = `!!document.querySelector('.codicon-debug-stackframe, .debug-top-stack-frame-line')`;
    assert(await ctx.until(async () => {
      await ctx.click(`[...document.querySelectorAll('.quick-input-list .monaco-list-row')].find(r => /^Node\\.js/.test(r.innerText.trim()))`, 200);
      return ctx.ev(stopped);
    }, 20000), 'No paro en el punto de parada');
    await ctx.snap('shot.png');
    await ctx.key('F5', 'F5', 116);
    assert(await ctx.until(`!(${stopped})`, 8000), 'No siguio despues de parar');
  },
};
