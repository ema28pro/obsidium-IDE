// Lo que en la app hace la ventana nativa (dialogos, zoom, importacion del instalador), con esa parte simulada.
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';

const beforeLoad = (ctx, source) => ctx.cdp('Page.addScriptToEvaluateOnNewDocument', { source });

/** Donde VS Code web guarda los ajustes: la base de datos del navegador. Con `value` escribe; sin el, lee. */
export const databaseFile = (ctx, name, value) => ctx.ev(`new Promise((done, fail) => {
  const open = indexedDB.open('vscode-web-db');
  open.onerror = () => fail(open.error);
  open.onsuccess = () => {
    const store = open.result.transaction('vscode-userdata-store', 'readwrite').objectStore('vscode-userdata-store');
    const request = ${value === undefined ? `store.get('/User/${name}')` : `store.put(new TextEncoder().encode(${JSON.stringify(value)}), '/User/${name}')`};
    request.onerror = () => fail(request.error);
    request.onsuccess = () => { open.result.close(); done(request.result instanceof Uint8Array ? new TextDecoder().decode(request.result) : String(request.result)); };
  };
})`);

const settingsFile = (ctx, suffix = '') => path.join(ctx.dataDir, 'User', `settings.json${suffix}`);

export const importResume = {
  id: 'import-resume',
  lesson: 'La importacion pendiente se borraba antes de hacerla: al cerrar la ventana a medias se perdia',
  title: 'Una importacion interrumpida sigue la proxima vez y no pisa la copia de los ajustes originales',
  async run(ctx) {
    // El otro editor, con sus ajustes.
    const { APPDATA } = process.env, other = path.join(ctx.dataDir, 'otro');
    fs.mkdirSync(path.join(other, 'Code/User'), { recursive: true });
    fs.writeFileSync(path.join(other, 'Code/User/settings.json'), '{"editor.tabSize":3}');
    process.env.APPDATA = other;
    try {
      await ctx.launch();
    } finally {
      process.env.APPDATA = APPDATA;
    }
    await beforeLoad(ctx, `(() => {
      const real = window.fetch, json = value => new Response(JSON.stringify(value));
      window.fetch = async (input, init) => {
        const url = String(input?.url ?? input);
        if (url === '/importar' && init?.method === 'DELETE') { localStorage.borrada = '1'; return new Response(null, { status: 204 }); }
        if (url === '/importar') return json({ editores: [{ id: 'Code', nombre: 'VS Code' }], pendiente: localStorage.borrada ? null : { id: 'Code', ajustes: true, extensiones: false } });
        if (url.startsWith('/importar/Code?') && init?.method === 'POST') {
          localStorage.intentos = Number(localStorage.intentos ?? 0) + 1;
          if (localStorage.intentos === '1') return new Promise(() => { }); // La ventana se cierra a medias.
        }
        return real(input, init);
      };
    })()`);
    fs.mkdirSync(path.dirname(settingsFile(ctx)), { recursive: true });
    fs.writeFileSync(settingsFile(ctx), '{ "original": true }');
    await ctx.reload();
    assert(await ctx.until(`localStorage.intentos === '1'`, 15000), 'No empezo la importacion pendiente');
    assert(!await ctx.ev(`localStorage.borrada`), 'La importacion pendiente se borro antes de terminar');
    await ctx.reload();
    assert(await ctx.until(`localStorage.borrada === '1'`, 15000), 'La importacion no siguio al volver, o no se dio por terminada');
    const check = () => {
      const [settings, backup] = ['', '.antes-de-importar'].map(suffix => fs.readFileSync(settingsFile(ctx, suffix), 'utf8'));
      assert(/tabSize/.test(settings), `No se copiaron los ajustes: ${settings}`);
      assert(/original/.test(backup), `La copia ya no es el original: ${backup}`);
    };
    check();

    // Repetirla no toca la copia del original.
    await ctx.ev(`localStorage.removeItem('borrada')`);
    await ctx.reload();
    assert(await ctx.until(`localStorage.borrada === '1'`, 15000), 'No se repitio la importacion');
    check();
  },
};

export const nativeWindow = {
  id: 'native-window',
  lesson: 'Con archivos y carpetas a la vez no se podian elegir carpetas, y el zoom inicial podia pisar el del usuario',
  title: 'El dialogo de archivos o carpetas deja elegir carpetas y el zoom guardado no pisa uno mas nuevo',
  async run(ctx) {
    const dir = path.join(ctx.dataDir, 'extensions', 'prueba.dialogo-0.0.1');
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({ name: 'dialogo', publisher: 'prueba', version: '0.0.1', engines: { vscode: '*' }, main: './main.js', activationEvents: ['onStartupFinished'] }));
    fs.writeFileSync(path.join(dir, 'main.js'), `exports.activate = () => { require('vscode').window.showOpenDialog({ canSelectFiles: true, canSelectFolders: true }); };`);
    await ctx.launch();
    await beforeLoad(ctx, `if (window === top) {
      window.llamadas = [];
      window.__TAURI_INTERNALS__ = { invoke: async (command, args) => {
        window.llamadas.push([command, args]);
        if (command.endsWith('|get_zoom')) return new Promise(done => window.zoomGuardado = done);
        if (command.endsWith('|set_zoom')) return args.level;
        return null;
      } };
    }`);
    await ctx.reload();
    const dialog = `window.llamadas?.find(([command]) => command.endsWith('|pick_open'))`;
    assert(await ctx.until(`!!${dialog}`, 20000), 'La extension no abrio el dialogo');
    assert(await ctx.ev(`${dialog}[1].args.directory`) === true, 'El dialogo no deja elegir carpetas');

    const zoom = `document.documentElement.style.getPropertyValue('--obsidium-zoom-factor')`;
    await ctx.key('=', 'Equal', 187, 2);
    assert(await ctx.until(`${zoom} === '1.2'`, 5000), `No cambio el zoom: ${await ctx.ev(zoom)}`);
    await ctx.ev(`window.zoomGuardado(5)`);
    await ctx.sleep(500);
    assert(await ctx.ev(zoom) === '1.2', 'El zoom guardado piso el que eligio el usuario');
  },
};
