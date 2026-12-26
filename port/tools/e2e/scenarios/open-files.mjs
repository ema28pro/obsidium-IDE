// "Abrir con Obsidium" sobre un archivo (openFiles.ts). La parte nativa se imita: aqui no hay ventana de Tauri.
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';

const tab = name => `[...document.querySelectorAll('.tabs-container .tab')].some(t => t.innerText.includes('${name}'))`;

export const openFiles = {
  id: 'open-files',
  lesson: 'El menu del Explorador solo salia en carpetas: un archivo no se podia abrir desde fuera',
  title: 'Un archivo pedido desde fuera se abre en la ventana, al arrancar y con ella ya abierta',
  async run(ctx) {
    const uri = name => {
      const file = path.join(ctx.wsDir, name);
      fs.writeFileSync(file, name);
      return JSON.stringify('/' + file.replaceAll('\\', '/'));
    };
    await ctx.launch();
    await ctx.cdp('Page.addScriptToEvaluateOnNewDocument', { source: `window.pendientes = [${uri('primero con espacio.txt')}];
      window.__TAURI_INTERNALS__ = { invoke: async command => { if (command === 'plugin:workbench|take_files') { return window.pendientes.splice(0); } throw new Error(command); } };` });
    await ctx.cdp('Page.reload');
    await ctx.sleep(600);
    assert(await ctx.until(tab('primero con espacio.txt'), 20000), 'No se abrio el archivo pedido al arrancar');
    await ctx.ev(`window.pendientes.push(${uri('segundo.txt')}, ${uri('tercero.txt')}); window.dispatchEvent(new Event('obsidium-open-files'))`);
    assert(await ctx.until(`${tab('segundo.txt')} && ${tab('tercero.txt')}`, 8000), 'No se abrieron con la ventana ya abierta');
  },
};
