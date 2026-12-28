// E2E 'reconnect': un corte de red corto no debe forzar a recargar la ventana del workbench.
// Un proxy TCP delante del servidor rompe de verdad las conexiones abiertas; simular el corte con
// CDP no garantiza que se cierren los WebSocket.
import fs from 'node:fs';
import path from 'node:path';
import net from 'node:net';
import { assert } from '../harness.mjs';

// El servidor comprueba Host y Origin, asi que el proxy cambia un puerto por el otro en los dos
// sentidos. Ambos deben tener las mismas cifras para no alterar las longitudes.
async function startProxy() {
  const sockets = new Set();
  const proxy = { target: 0, port: 0, offline: false, cuts: 0 };
  const swap = (from, to) => (data) => Buffer.from(data.toString('latin1').replaceAll(`127.0.0.1:${from}`, `127.0.0.1:${to}`), 'latin1');
  const server = net.createServer((client) => {
    if (proxy.offline) return client.destroy();
    const upstream = net.connect(proxy.target, '127.0.0.1');
    const toServer = swap(proxy.port, proxy.target);
    const toClient = swap(proxy.target, proxy.port);
    client.on('data', (d) => upstream.write(toServer(d)));
    upstream.on('data', (d) => client.write(toClient(d)));
    for (const [a, b] of [[client, upstream], [upstream, client]]) {
      sockets.add(a);
      a.on('error', () => {});
      a.on('close', () => { sockets.delete(a); b.destroy(); });
    }
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  proxy.port = server.address().port;
  proxy.cut = () => {
    proxy.offline = true;
    proxy.cuts = sockets.size;
    for (const s of sockets) s.destroy();
  };
  proxy.close = () => { proxy.cut(); server.close(); };
  return proxy;
}

export const reconnect = {
  id: 'reconnect',
  lesson: 'Reconexion automatica tras un corte de red corto',
  title: 'Un corte de red de 4 segundos no obliga a recargar la ventana',
  async run(ctx) {
    fs.writeFileSync(path.join(ctx.wsDir, 'nota.txt'), 'linea inicial\n');
    const notaPath = path.join(ctx.wsDir, 'nota.txt');
    const pid1Path = path.join(ctx.wsDir, 'pid1.txt');
    const pid2Path = path.join(ctx.wsDir, 'pid2.txt');

    const proxy = await startProxy();
    await ctx.launch({
      trust: true,
      urlTransform: (url) => {
        proxy.target = Number(new URL(url).port);
        assert(String(proxy.target).length === String(proxy.port).length, 'Los puertos no tienen las mismas cifras');
        return url.replaceAll(`127.0.0.1:${proxy.target}`, `127.0.0.1:${proxy.port}`);
      },
    });

    const typeChars = async (str) => {
      for (const ch of str) {
        await ctx.cdp('Input.dispatchKeyEvent', { type: 'char', text: ch, unmodifiedText: ch });
        await ctx.sleep(25);
      }
    };

    const focusAndWritePid = async (filename) => {
      const okClick = await ctx.click(`([...document.querySelectorAll('.terminal-wrapper .xterm-screen, .terminal .xterm')].find(e => e.getBoundingClientRect().width > 50 && e.getBoundingClientRect().height > 20))`, 4000);
      if (!okClick) return null;
      await ctx.sleep(250);
      // Ruta completa: tras el proxy la autoridad no coincide y el terminal abre en la carpeta personal.
      await typeChars(`Set-Content '${path.join(ctx.wsDir, filename)}' $PID`);
      await ctx.sleep(150);
      await ctx.key('Enter', 'Enter', 13, 0, '\r');
      const p = path.join(ctx.wsDir, filename);
      const existe = await ctx.until(() => fs.existsSync(p) && fs.statSync(p).size > 0, 7000, 200);
      return existe ? fs.readFileSync(p, 'utf8').replace(/\0/g, '').trim() : null;
    };

    // Terminal abierto y PID del shell antes del corte.
    await ctx.runCommand('Terminal: Create New Terminal', '^Terminal: Create New Terminal');
    await ctx.click(`[...document.querySelectorAll('.monaco-dialog-box .monaco-button, .monaco-dialog-box a.monaco-text-button')].find(b => /Trust Folder/i.test(b.textContent.trim()))`, 3000);
    const termOk = await ctx.until(`!!document.querySelector('.terminal-wrapper .xterm')`, 10000);
    assert(termOk, 'No se abrio el terminal integrado');
    await ctx.sleep(2800);

    const pid1 = await focusAndWritePid('pid1.txt');
    ctx.note(`PID del terminal antes del corte: ${pid1}`);
    assert(pid1 && /^\d+$/.test(pid1), `No se obtuvo el PID inicial del terminal (${JSON.stringify(pid1)})`);

    // Corte de red de 4 segundos y restaura.
    proxy.cut();
    ctx.note(`conexiones cortadas: ${proxy.cuts}`);
    assert(proxy.cuts >= 4, 'El corte no afecto a las conexiones del workbench');
    await ctx.sleep(4000);
    proxy.offline = false;
    const tRestaurado = Date.now();
    ctx.note('Red restaurada tras 4 s de corte');

    // Mismo terminal: escribe el PID de nuevo. Espera hasta 40 s a la reconexion.
    const okClick = await ctx.click(`([...document.querySelectorAll('.terminal-wrapper .xterm-screen, .terminal .xterm')].find(e => e.getBoundingClientRect().width > 50 && e.getBoundingClientRect().height > 20))`, 4000);
    await ctx.sleep(300);
    await typeChars(`Set-Content '${pid2Path}' $PID`);
    await ctx.key('Enter', 'Enter', 13, 0, '\r');
    const pid2Ok = await ctx.until(() => fs.existsSync(pid2Path) && fs.statSync(pid2Path).size > 0, 30000, 300);
    const pid2 = pid2Ok ? fs.readFileSync(pid2Path, 'utf8').replace(/\0/g, '').trim() : null;
    const msEspera = Date.now() - tRestaurado;
    ctx.note(`PID del terminal tras el corte: ${pid2} (${msEspera} ms de espera)`);
    assert(pid2 && /^\d+$/.test(pid2), `El terminal no escribio el PID tras el corte (pid2=${JSON.stringify(pid2)})`);
    assert(pid2 === pid1, `El terminal cambio de PID tras el corte de red: antes=${pid1}, despues=${pid2}`);

    // 1) Sin dialogo ni notificacion que ofrezca "Reload Window" o "Cannot reconnect".
    const ofertaRecarga = await ctx.ev(`(() => {
      const sel = '.monaco-dialog-box, .monaco-notification, [role="dialog"], .toast';
      const texto = [...document.querySelectorAll(sel)].map((e) => e.textContent || '').join(' ');
      return /reload window|cannot reconnect|recargar ventana|no se pudo reconectar/i.test(texto);
    })()`);
    assert(!ofertaRecarga, 'Aparecio un dialogo o notificacion que ofrece recargar la ventana tras el corte');

    // 3) Editar nota.txt y Ctrl+S: los bytes en disco deben cambiar.
    const antes = fs.readFileSync(notaPath, 'utf8');
    await ctx.quickOpen('nota.txt');
    await ctx.until('!!document.querySelector(".monaco-editor")', 8000);
    await ctx.click('document.querySelector(".monaco-editor")', 4000);
    await ctx.sleep(300);
    await ctx.typeText('edicion despues del corte');
    await ctx.key('s', 'KeyS', 83, 2);
    const guardo = await ctx.until(() => fs.readFileSync(notaPath, 'utf8') !== antes, 10000, 200);
    const despues = fs.readFileSync(notaPath, 'utf8');
    assert(guardo && despues.includes('edicion despues del corte'), 'Ctrl+S no guardo nota.txt en disco despues del corte');
    ctx.note('nota.txt editado y guardado en disco despues del corte');

    // 4) Un archivo creado desde fuera debe aparecer en el Explorador.
    const extPath = path.join(ctx.wsDir, 'nota-externa.txt');
    fs.writeFileSync(extPath, 'creado desde fuera\n');
    const aparece = await ctx.until(`(() => {
      return [...document.querySelectorAll('.explorer-folders-view .monaco-list-row')].some((r) => /nota-externa\.txt/i.test(r.innerText));
    })()`, 10000, 200);
    assert(aparece, 'El archivo creado desde afuera no aparecio en el Explorador');
    ctx.note('Archivo creado desde afuera visible en el Explorador');

    await ctx.snap('shot.png');
    proxy.close();
  },
};
