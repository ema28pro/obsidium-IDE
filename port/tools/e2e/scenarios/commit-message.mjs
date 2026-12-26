// Boton de commit con IA. Un claude.exe falso apunta lo que recibe: no se gasta cuota ni sale nada del equipo.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';

const FALSO = `const fs = require('node:fs'), path = require('node:path');
const dir = path.dirname(process.execPath), texto = fs.readFileSync(0, 'utf8');
fs.writeFileSync(path.join(dir, 'pid.txt'), String(process.pid));
fs.writeFileSync(path.join(dir, 'recibido.txt'), texto);
setTimeout(() => console.log('feat: mensaje de prueba'), texto.includes('ESPERAR') ? 30000 : 0);`;

const LESSON = 'Peticion del usuario: generar el commit con Claude o Antigravity, sin .env y preguntando si hay demasiados cambios';
const bar = `[...document.querySelectorAll('.scm-view .scm-input .action-label')].filter(e => e.getBoundingClientRect().width > 0)`;
const box = `document.querySelector('.scm-view .scm-input .view-lines')?.innerText.replace(/\\s+/g, ' ').trim()`;
const filled = file => () => fs.existsSync(file) && fs.statSync(file).size > 0;

/** Abre Source Control con cambios, dos .env y el Claude falso, y lo elige en la flecha. */
async function generate(ctx, prepare = () => { }) {
  const dir = path.join(ctx.dataDir, 'extensions', 'anthropic.claude-code-0.0.1');
  const bin = path.join(dir, 'resources/native-binary');
  fs.mkdirSync(bin, { recursive: true });
  fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({ name: 'claude-code', publisher: 'Anthropic', version: '0.0.1', engines: { vscode: '*' } }));
  fs.writeFileSync(path.join(dir, 'falso.js'), FALSO);
  const compiled = spawnSync(process.execPath, ['build', '--compile', path.join(dir, 'falso.js'), '--outfile', path.join(bin, 'claude.exe')], { encoding: 'utf8' });
  assert(compiled.status === 0, `No se pudo crear el claude.exe falso: ${compiled.stderr}`);
  const received = path.join(bin, 'recibido.txt');

  const write = (name, text) => fs.writeFileSync(path.join(ctx.wsDir, name), text);
  write('a.txt', 'uno\n');
  write('.env', 'CLAVE=vieja\n');
  ctx.git(['init', '-b', 'main']);
  ctx.git(['add', '.']);
  ctx.git(['-c', 'user.name=Test', '-c', 'user.email=test@example.com', 'commit', '-m', 'commit anterior']);
  write('a.txt', 'uno\nCAMBIO_VISIBLE\n');
  write('.env', 'CLAVE=SECRETO_UNO\n');
  write('.env.local', 'CLAVE=SECRETO_DOS\n');
  write('nuevo.txt', 'ARCHIVO_NUEVO\n');
  prepare(write);
  await ctx.launch();

  assert(await ctx.click(`document.querySelector('.activitybar a.action-label[aria-label*="Source Control"]')`, 8000), 'No se pudo abrir Source Control');
  assert(await ctx.until(`(${bar}).length === 2`, 15000), 'Falta el boton o la flecha para elegir');

  // Copilot esta sin configurar y Claude instalado: la flecha ofrece los dos.
  const items = `[document, ...[...document.querySelectorAll('.shadow-root-host')].map(h => h.shadowRoot)].flatMap(r => [...(r?.querySelectorAll('.monaco-menu .action-item') ?? [])]).filter(e => e.getBoundingClientRect().width > 0)`;
  await ctx.sleep(1500); // El panel aun se esta colocando.
  await ctx.click(`(${bar})[1]`, 3000);
  await ctx.sleep(600);
  const names = await ctx.ev(`${items}.map(e => e.textContent.trim())`);
  ctx.note(JSON.stringify(names));
  await ctx.snap('elegir.png');
  assert(names.includes('Generate Commit Message') && names.includes('Generate Commit Message with Claude Code'), 'No se puede elegir entre Copilot y Claude');
  await ctx.click(`${items}.find(e => e.textContent.trim() === 'Generate Commit Message with Claude Code')`, 3000);
  return { write, received, bin };
}

export const commitMessage = {
  id: 'commit-message',
  lesson: LESSON,
  title: 'El mensaje de commit se genera con Claude Code, sin claves, y se puede cancelar',
  async run(ctx) {
    const { write, received, bin } = await generate(ctx);
    assert(await ctx.until(`(${box}) === 'feat: mensaje de prueba'`, 12000), `El mensaje no llego a la caja: ${await ctx.ev(box)}`);
    const sent = fs.readFileSync(received, 'utf8');
    assert(/CAMBIO_VISIBLE/.test(sent) && /ARCHIVO_NUEVO/.test(sent) && /commit anterior/.test(sent), `Faltan cambios en lo enviado: ${sent}`);
    assert(!/SECRETO|CLAVE/.test(sent), 'Se envio el contenido de un .env');

    // Mientras espera, el mismo boton cancela y cierra el programa.
    write('a.txt', 'uno\nESPERAR\n');
    fs.rmSync(received);
    await ctx.click(`(${bar})[0]`, 3000);
    assert(await ctx.until(filled(received), 10000), 'El boton no recuerda a Claude');
    assert(!/mensaje de prueba/.test(fs.readFileSync(received, 'utf8')), 'Tomo su propio mensaje por un borrador del usuario');
    const pid = Number(fs.readFileSync(path.join(bin, 'pid.txt'), 'utf8'));
    const alive = () => { try { return process.kill(pid, 0); } catch { return false; } };
    assert(alive(), 'El programa termino antes de cancelar');
    await ctx.click(`(${bar})[0]`, 3000);
    assert(await ctx.until(() => !alive(), 5000), 'Cancelar no cerro el programa');
  },
};

export const commitMessageLarge = {
  id: 'commit-message-large',
  lesson: LESSON,
  title: 'Con demasiados cambios pregunta antes de enviarlos',
  async run(ctx) {
    const { received } = await generate(ctx, write => {
      for (let i = 0; i < 30; i++) write(`grande-${i}.txt`, 'LINEA_GRANDE\n'.repeat(400));
    });
    const options = `[...document.querySelectorAll('.quick-input-list .monaco-list-row')]`;
    assert(await ctx.until(`(${options}).length === 3`, 8000), 'No pregunto con demasiados cambios');
    await ctx.snap('demasiados.png');
    assert(!fs.existsSync(received), 'Se envio antes de preguntar');
    await ctx.click(`(${options})[0]`, 3000);
    assert(await ctx.until(filled(received), 10000), 'No se envio el resumen');
    const summary = fs.readFileSync(received, 'utf8');
    assert(/grande-29\.txt/.test(summary) && !/LINEA_GRANDE|CAMBIO_VISIBLE|SECRETO/.test(summary), `El resumen no es solo un resumen: ${summary.slice(0, 500)}`);
    await ctx.snap('shot.png');
  },
};
