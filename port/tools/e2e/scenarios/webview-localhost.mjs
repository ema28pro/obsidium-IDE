// Un panel que incrusta un servidor local que, como el de Antigravity, solo admite `localhost` y 127.0.0.1.
import fs from 'node:fs';
import path from 'node:path';
import { createServer } from 'node:http';
import { assert } from '../harness.mjs';

export const webviewLocalhost = {
  id: 'webview-localhost',
  lesson: 'Antigravity: "Couldn\'t load this view"',
  title: 'El panel de Antigravity puede incrustar su servidor local',
  async run(ctx) {
    const server = createServer((_, res) => res.writeHead(200, {
      'Content-Type': 'text/html',
      'Content-Security-Policy': "frame-ancestors 'self' http://localhost:* http://127.0.0.1:* vscode-webview:",
    }).end('<title>panel</title>panel-incrustado'));
    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    try {
      const folder = path.join(ctx.dataDir, 'extensions/google.google-antigravity-0.0.1');
      fs.mkdirSync(folder, { recursive: true });
      fs.writeFileSync(path.join(folder, 'package.json'), JSON.stringify({
        name: 'google-antigravity', publisher: 'google', version: '0.0.1', engines: { vscode: '^1.80.0' }, main: './main.js',
        activationEvents: ['onStartupFinished'],
        contributes: { views: { explorer: [{ id: 'prueba.panel', name: 'Panel de prueba', type: 'webview' }] } },
      }));
      fs.writeFileSync(path.join(folder, 'main.js'), `const vscode = require('vscode');
        exports.activate = () => {
          vscode.window.registerWebviewViewProvider('prueba.panel', { resolveWebviewView(view) {
            view.webview.options = { enableScripts: true };
            view.webview.html = '<iframe src="http://127.0.0.1:${server.address().port}/"></iframe>';
          } });
          setTimeout(() => vscode.commands.executeCommand('prueba.panel.focus'), 500);
        };`);
      await ctx.launch();
      const shown = await ctx.until(async () => (await ctx.evalInFrames('document.body?.innerText'))
        .some((frame) => frame.value === 'panel-incrustado'), 20000, 500);
      assert(shown, 'El panel no mostro el contenido del servidor local');
    } finally {
      server.close();
    }
  },
};
