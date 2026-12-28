// Escenarios de terminal integrado: perfiles (PowerShell, CMD, Git Bash) y persistencia al ocultar/recargar.
import fs from 'node:fs';
import path from 'node:path';
import { assert } from '../harness.mjs';

export const terminalProfiles = {
  id: 'terminal-profiles',
  lesson: 'SideX #117, Terax #515',
  title: 'Abrir PowerShell, Command Prompt y Git Bash desde el menu de perfiles y ejecutar comando',
  async run(ctx) {
    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), JSON.stringify({
        'git.openRepositoryInParentFolders': 'never',
      }, null, 2));
    }

    await ctx.launch({ trust: true });

    // Abrir el panel de terminal para acceder al menu de perfiles
    await ctx.runCommand('Terminal: Create New Terminal', '^Terminal: Create New Terminal');
    const panelOk = await ctx.until(`!!document.querySelector('.terminal-wrapper .xterm')`, 10000);
    assert(panelOk, 'No se abrio el panel de terminal inicial');
    await ctx.sleep(1500);

    // VS Code dibuja los menus contextuales dentro de .shadow-root-host (Shadow DOM)
    const visibleMenuLabelsExpr = `(() => {
      const roots = [document, ...[...document.querySelectorAll('.shadow-root-host')].map(h => h.shadowRoot).filter(Boolean)];
      const items = [];
      for (const r of roots) {
        for (const el of r.querySelectorAll('.monaco-menu .action-label')) {
          const b = el.getBoundingClientRect();
          if (b.width > 0 && b.height > 0) items.push(el);
        }
      }
      return items;
    })()`;

    async function openProfileMenu() {
      const dropExpr = `(
        document.querySelector('.part.panel [aria-label*="Launch Profile"]') ||
        document.querySelector('.part.panel .monaco-dropdown-with-primary .monaco-dropdown .action-label') ||
        document.querySelector('.part.panel .monaco-dropdown-with-primary .monaco-dropdown a')
      )`;
      for (let attempt = 0; attempt < 2; attempt++) {
        const clicked = await ctx.click(dropExpr, 5000);
        if (!clicked) throw new Error('No se encontro el boton desplegable de perfiles de terminal');
        const menuOk = await ctx.until(`(${visibleMenuLabelsExpr}).length > 0`, 3000);
        if (menuOk) {
          await ctx.sleep(250);
          return await ctx.ev(`(${visibleMenuLabelsExpr}).map(e => e.textContent.trim()).filter(Boolean)`);
        }
      }
      const diag = await ctx.ev(`[...document.querySelectorAll('.context-view')].map(c => c.innerText.replace(/\\s+/g, ' ').slice(0, 120))`);
      throw new Error(`No se abrio el menu desplegable de perfiles de terminal. contextViews=${JSON.stringify(diag)}`);
    }

    const menuItems = await openProfileMenu();
    ctx.note(`perfiles visibles en menu: ${JSON.stringify(menuItems)}`);
    // Cerrar menu antes de iterar
    await ctx.key('Escape', 'Escape', 27, 0);
    await ctx.sleep(250);

    const profiles = [
      {
        name: 'PowerShell',
        re: /PowerShell/i,
        outFile: 'ps.txt',
        cmd: "[IO.File]::WriteAllText((Join-Path $PWD ps.txt),'PS_OK')",
        expect: 'PS_OK',
      },
      {
        name: 'Command Prompt',
        re: /Command Prompt/i,
        outFile: 'cmd.txt',
        cmd: 'echo CMD_OK> cmd.txt',
        expect: 'CMD_OK',
      },
      {
        name: 'Git Bash',
        re: /Git Bash/i,
        outFile: 'bash.txt',
        cmd: 'printf BASH_OK > bash.txt',
        expect: 'BASH_OK',
      },
    ];

    const failures = [];
    for (const prof of profiles) {
      const items = await openProfileMenu();
      const idx = items.findIndex((t) => prof.re.test(t));
      if (idx === -1) {
        await ctx.key('Escape', 'Escape', 27, 0);
        failures.push(`Perfil '${prof.name}' no aparece en el menu (${JSON.stringify(items)})`);
        ctx.note(`${prof.name}: NO EN MENU`);
        continue;
      }
      const clickedItem = await ctx.click(`(${visibleMenuLabelsExpr}).find(e => ${prof.re.toString()}.test(e.textContent.trim()))`, 4000);
      if (!clickedItem) {
        failures.push(`No se pudo hacer clic en perfil '${prof.name}'`);
        continue;
      }
      await ctx.sleep(2500);
      // Enfocar el terminal activo visible
      await ctx.click(`([...document.querySelectorAll('.terminal-wrapper .xterm-screen, .terminal .xterm')].find(e => e.getBoundingClientRect().width > 50 && e.getBoundingClientRect().height > 20))`, 4000);
      await ctx.sleep(250);
      await ctx.typeText(prof.cmd);
      await ctx.sleep(150);
      await ctx.key('Enter', 'Enter', 13, 0, '\r');

      const outPath = path.join(ctx.wsDir, prof.outFile);
      const ok = await ctx.until(() => fs.existsSync(outPath) && fs.statSync(outPath).size > 0, 7000, 200);
      const content = ok ? fs.readFileSync(outPath, 'utf8').trim() : '';
      ctx.note(`${prof.name}: archivo=${prof.outFile} existe=${ok} contenido=${JSON.stringify(content)}`);
      if (!ok || !content.includes(prof.expect)) {
        failures.push(`${prof.name} no escribio '${prof.expect}' en ${prof.outFile} (existe=${ok}, contenido=${JSON.stringify(content)})`);
      }
    }

    await ctx.snap('shot.png');
    assert(failures.length === 0, failures.join('; '));
  },
};

export const terminalSurvives = {
  id: 'terminal-survives',
  lesson: 'RSCode #897, Codetta #4, Terax #134',
  title: 'El terminal sigue vivo (mismo PID) tras ocultar/mostrar el panel; reportar tras recargar',
  async run(ctx) {
    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), JSON.stringify({
        'git.openRepositoryInParentFolders': 'never',
      }, null, 2));
    }

    await ctx.launch({ trust: true });

    const typeChars = async (str) => {
      for (const ch of str) {
        await ctx.cdp('Input.dispatchKeyEvent', { type: 'char', text: ch, unmodifiedText: ch });
        await ctx.sleep(35);
      }
    };

    const focusAndWritePid = async (filename, waitMs = 5000) => {
      const okClick = await ctx.click(`([...document.querySelectorAll('.terminal-wrapper .xterm-screen, .terminal .xterm')].find(e => e.getBoundingClientRect().width > 50 && e.getBoundingClientRect().height > 20))`, 4000);
      if (!okClick) return null;
      await ctx.sleep(200);
      const active = await ctx.ev(`document.activeElement ? document.activeElement.tagName + '.' + document.activeElement.className : 'none'`);
      ctx.note(`foco antes de ${filename}: ${active}`);
      await typeChars(`Set-Content ${filename} $PID`);
      await ctx.sleep(100);
      await ctx.key('Enter', 'Enter', 13, 0, '\r');
      const p = path.join(ctx.wsDir, filename);
      const exists = await ctx.until(() => fs.existsSync(p) && fs.statSync(p).size > 0, waitMs, 150);
      return exists ? fs.readFileSync(p, 'utf8').replace(/\0/g, '').trim() : null;
    };

    // 1. Crear terminal y obtener PID inicial
    await ctx.runCommand('Terminal: Create New Terminal', '^Terminal: Create New Terminal');
    const termOk = await ctx.until(`!!document.querySelector('.terminal-wrapper .xterm')`, 10000);
    assert(termOk, 'No se abrio el terminal integrado');
    await ctx.sleep(1600);

    const pid1 = await focusAndWritePid('pid1.txt');
    ctx.note(`PID inicial: ${pid1}`);
    assert(pid1 && /^\d+$/.test(pid1), `No se obtuvo PID inicial del terminal (${JSON.stringify(pid1)})`);

    // 2. Ocultar el panel inferior y comprobar que se oculto
    await ctx.runCommand('View: Toggle Panel Visibility', '^View: Toggle Panel Visibility');
    const hidden = await ctx.until(`(() => {
      const p = document.querySelector('.part.panel');
      return !p || p.getBoundingClientRect().height === 0 || p.style.display === 'none';
    })()`, 5000);
    ctx.note(`panel oculto=${hidden}`);
    assert(hidden, 'El panel inferior no se oculto');
    await ctx.sleep(300);

    // 3. Mostrar el panel inferior y comprobar que sigue el MISMO PID
    await ctx.runCommand('View: Toggle Panel Visibility', '^View: Toggle Panel Visibility');
    const shown = await ctx.until(`(() => {
      const t = document.querySelector('.terminal-wrapper .xterm');
      return !!(t && t.getBoundingClientRect().height > 20);
    })()`, 6000);
    assert(shown, 'El panel de terminal no reaparecio al mostrar el panel');
    await ctx.sleep(300);

    const pid2 = await focusAndWritePid('pid2.txt');
    ctx.note(`PID tras ocultar y mostrar panel: ${pid2}`);
    assert(pid2 === pid1, `El shell cambio o murio al ocultar/mostrar el panel: antes=${pid1}, despues=${pid2}`);

    // 4. Recargar la pagina y reportar que ocurre con el terminal
    await ctx.reload();
    await ctx.sleep(1200);

    let panelVisibleAfterReload = await ctx.ev(`(() => {
      const p = document.querySelector('.part.panel');
      return !!(p && p.getBoundingClientRect().height > 20);
    })()`);
    let hasTermAfterReload = await ctx.ev(`!!document.querySelector('.terminal-wrapper .xterm')`);
    ctx.note(`tras recargar: panelVisible=${panelVisibleAfterReload}, xtermPresente=${hasTermAfterReload}`);

    if (!panelVisibleAfterReload) {
      await ctx.runCommand('View: Toggle Panel Visibility', '^View: Toggle Panel Visibility');
      await ctx.sleep(600);
      hasTermAfterReload = await ctx.ev(`!!document.querySelector('.terminal-wrapper .xterm')`);
      ctx.note(`tras abrir panel post-recarga: xtermPresente=${hasTermAfterReload}`);
    }

    let pid3 = null;
    if (hasTermAfterReload) {
      await ctx.sleep(500);
      pid3 = await focusAndWritePid('pid3.txt', 4500);
    }
    await ctx.snap('shot.png');
    const reloadSummary = pid3 === pid1
      ? `SOBREVIVIO MISMO PID (${pid3})`
      : pid3
        ? `NUEVO SHELL (PID ${pid3} != ${pid1})`
        : hasTermAfterReload
          ? 'xterm visible pero no respondio al comando'
          : 'terminal no restaurado tras recargar';
    ctx.note(`despues de recargar: ${reloadSummary}`);
  },
};

export const terminalReload = {
  id: 'terminal-reload',
  lesson: 'RSCode #897, Codetta #4, Terax #134',
  title: 'Tras recargar la pagina el terminal se restaura y responde con el mismo PID (sesion persistente)',
  async run(ctx) {
    for (const sub of ['User', 'Machine']) {
      fs.mkdirSync(path.join(ctx.dataDir, sub), { recursive: true });
      fs.writeFileSync(path.join(ctx.dataDir, sub, 'settings.json'), JSON.stringify({
        'git.openRepositoryInParentFolders': 'never',
      }, null, 2));
    }

    await ctx.launch({ trust: false });

    const typeChars = async (str) => {
      for (const ch of str) {
        await ctx.cdp('Input.dispatchKeyEvent', { type: 'char', text: ch, unmodifiedText: ch });
        await ctx.sleep(40);
      }
    };

    const focusAndWritePid = async (filename, waitMs = 6000) => {
      const okClick = await ctx.click(`([...document.querySelectorAll('.terminal-wrapper .xterm-screen, .terminal .xterm')].find(e => e.getBoundingClientRect().width > 50 && e.getBoundingClientRect().height > 20))`, 4000);
      if (!okClick) return null;
      await ctx.sleep(250);
      const active = await ctx.ev(`document.activeElement ? document.activeElement.tagName + '.' + document.activeElement.className : 'none'`);
      ctx.note(`foco antes de ${filename}: ${active}`);
      await typeChars(`Set-Content ${filename} $PID`);
      await ctx.sleep(150);
      await ctx.key('Enter', 'Enter', 13, 0, '\r');
      const p = path.join(ctx.wsDir, filename);
      const exists = await ctx.until(() => fs.existsSync(p) && fs.statSync(p).size > 0, waitMs, 200);
      return exists ? fs.readFileSync(p, 'utf8').replace(/\0/g, '').trim() : null;
    };

    // 1. Abrir terminal (aceptar Trust Folder & Continue si aparece) y obtener PID inicial
    await ctx.runCommand('Terminal: Create New Terminal', '^Terminal: Create New Terminal');
    await ctx.sleep(600);
    await ctx.click(`[...document.querySelectorAll('.monaco-dialog-box .monaco-button, .monaco-dialog-box a.monaco-text-button')].find(b => /Trust Folder/i.test(b.textContent.trim()))`, 4000);
    const termOk = await ctx.until(`!!document.querySelector('.terminal-wrapper .xterm')`, 10000);
    assert(termOk, 'No se abrio el terminal integrado');
    await ctx.sleep(2800);

    let pid1 = await focusAndWritePid('pid1.txt', 6000);
    if (!pid1) {
      await ctx.sleep(2000);
      pid1 = await focusAndWritePid('pid1.txt', 5000);
    }
    ctx.note(`PID antes de recargar: ${pid1}`);
    assert(pid1 && /^\d+$/.test(pid1), `No se obtuvo PID inicial del terminal (${JSON.stringify(pid1)})`);

    const logsBefore = ctx.getLogs();

    // 2. Recargar la pagina y dar hasta 15 s para restaurar y responder
    await ctx.reload();
    const reloadT0 = Date.now();
    const reloadDeadline = reloadT0 + 15000;

    // Esperar a que el panel o el terminal se restauren solos
    const autoRestored = await ctx.until(`(() => {
      const p = document.querySelector('.part.panel');
      const x = document.querySelector('.terminal-wrapper .xterm');
      return !!(p && p.getBoundingClientRect().height > 20 && x);
    })()`, 3500, 200);
    ctx.note(`restaurado automaticamente tras recargar: ${autoRestored}`);

    if (!autoRestored) {
      const panelVisible = await ctx.ev(`(() => {
        const p = document.querySelector('.part.panel');
        return !!(p && p.getBoundingClientRect().height > 20);
      })()`);
      if (!panelVisible) {
        await ctx.runCommand('View: Toggle Panel Visibility', '^View: Toggle Panel Visibility');
      }
    }

    const xtermAfter = await ctx.until(`(() => {
      const x = document.querySelector('.terminal-wrapper .xterm');
      return !!(x && x.getBoundingClientRect().height > 20);
    })()`, Math.max(2000, reloadDeadline - Date.now()), 200);
    const tabTitle = await ctx.ev(`document.querySelector('.part.panel .composite-bar, .terminal-tabs-entry, .part.panel .title-actions')?.innerText?.replace(/\\s+/g, ' ')?.trim() || ''`);
    ctx.note(`tras recargar: xtermVisible=${xtermAfter}, panelHeader=${JSON.stringify(tabTitle)}`);

    let pid2 = null;
    if (xtermAfter) {
      await ctx.sleep(2000);
      pid2 = await focusAndWritePid('pid2.txt', Math.max(4000, reloadDeadline - Date.now()));
      if (!pid2 && Date.now() < reloadDeadline - 1500) {
        pid2 = await focusAndWritePid('pid2.txt', Math.max(2000, reloadDeadline - Date.now()));
      }
    }
    const waitedAfterReloadMs = Date.now() - reloadT0;
    ctx.note(`tiempo esperado tras recargar: ${waitedAfterReloadMs}ms`);

    await ctx.snap('shot.png');

    const logsAfter = ctx.getLogs();
    const newCons = logsAfter.consoleErrors.filter((l) => !logsBefore.consoleErrors.includes(l));
    const newSrv = logsAfter.serverStderr.slice(logsBefore.serverStderr.length);
    ctx.note(`PID tras recargar: ${pid2}`);
    ctx.note(`consola nueva tras recargar: ${JSON.stringify(newCons.slice(0, 8))}`);
    ctx.note(`stderr servidor nuevo tras recargar: ${JSON.stringify(newSrv.slice(-10))}`);

    assert(xtermAfter, 'El terminal no se restauro tras recargar la pagina');
    assert(pid2 && /^\d+$/.test(pid2), `El terminal restaurado tras recargar no respondio al comando dentro de 15 s (pid2=${JSON.stringify(pid2)})`);
    assert(pid2 === pid1, `Tras recargar se abrio un shell distinto en vez de reconectar el persistente: antes=${pid1}, despues=${pid2}`);
  },
};

export const terminalScenarios = [terminalProfiles, terminalSurvives, terminalReload];
