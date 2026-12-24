// El motor de extensiones de dentro de la ventana solo arranca si una extension lo necesita.
import fs from 'node:fs';
import path from 'node:path';
import { assert, assertEq } from '../harness.mjs';

const MOTORES = `document.querySelectorAll('iframe.web-worker-ext-host-iframe').length`;

export const webHostIdle = {
  id: 'web-host-idle',
  lesson: 'Arrancaba siempre un segundo motor de extensiones que ninguna integrada usa',
  title: 'Sin extensiones que lo necesiten, el motor de la ventana no arranca',
  async run(ctx) {
    await ctx.launch({ trust: true });
    await ctx.sleep(10000);
    assertEq(await ctx.ev(MOTORES), 0, 'motores en la ventana');
  },
};

export const webHostNeeded = {
  id: 'web-host-needed',
  lesson: 'Las extensiones que solo tienen version web necesitan el motor de la ventana',
  title: 'Con una extension solo web, el motor de la ventana arranca y la ejecuta',
  async run(ctx) {
    // Antes de arrancar: el servidor lee la carpeta de extensiones al empezar.
    const dir = path.join(ctx.dataDir, 'extensions', 'obsidium-e2e.solo-web-0.0.1');
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({
      name: 'solo-web', publisher: 'obsidium-e2e', version: '0.0.1', engines: { vscode: '*' },
      browser: './extension.js', activationEvents: ['onStartupFinished'],
      capabilities: { untrustedWorkspaces: { supported: true } },
    }));
    fs.writeFileSync(path.join(dir, 'extension.js'), `const v = require('vscode');
exports.activate = () => { const i = v.window.createStatusBarItem(1, 1000); i.text = 'solo-web-activa'; i.show(); };
`);
    await ctx.launch({ trust: true });
    const activa = await ctx.until(`document.querySelector('.part.statusbar')?.textContent.includes('solo-web-activa') ?? false`, 25000, 250);
    assertEq(await ctx.ev(MOTORES), 1, 'motores en la ventana');
    assert(activa, 'La extension solo web no se activo');
  },
};
