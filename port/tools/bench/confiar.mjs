// Se conecta por CDP durante el calentamiento para confiar en la carpeta,
// abrir archivos de prueba si aplica, leer WebGL y guardar una captura.
// Uso: bun|node confiar.mjs <puerto> <captura.png> [--open] [--file <ruta>]... [--ext-ids <id1,id2>]
import { writeFileSync } from 'node:fs';
import { posix } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const rawArgs = process.argv.slice(2);
const files = [];
const extIds = [];
let shouldOpen = false;
const positional = [];

for (let i = 0; i < rawArgs.length; i++) {
	const a = rawArgs[i];
	if (a === '--open') {
		shouldOpen = true;
	} else if (a === '--file' && i + 1 < rawArgs.length) {
		files.push(rawArgs[++i]);
	} else if (a === '--ext-ids' && i + 1 < rawArgs.length) {
		for (const id of rawArgs[++i].split(',')) {
			const norm = id.trim().toLowerCase();
			if (norm) { extIds.push(norm); }
		}
	} else {
		positional.push(a);
	}
}

const [port, shotPath] = positional;
if (!port || !shotPath) {
	throw new Error('Uso: confiar.mjs <puerto> <captura.png> [--open] [--file <ruta>]... [--ext-ids <ids>]');
}

const until = async (what, seconds, get, stepMs = 250) => {
	const end = Date.now() + seconds * 1000;
	while (Date.now() < end) {
		const value = await get().catch(() => undefined);
		if (value) { return value; }
		await sleep(stepMs);
	}
	throw new Error(`No llego a tiempo: ${what}`);
};

const page = await until('la ventana CDP', 60, async () => {
	const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
	return targets.find((t) =>
		t.type === 'page' && (t.url.startsWith('http://127.0.0.1') || t.url.startsWith('vscode-file://'))
	);
});

const socket = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
	socket.onopen = resolve;
	socket.onerror = (err) => reject(new Error(`Error WebSocket CDP: ${err.message || 'conexion'}`));
});

const pending = new Map();
let nextId = 0;
socket.onmessage = ({ data }) => {
	const msg = JSON.parse(data);
	if (!msg.id) { return; }
	const cb = pending.get(msg.id);
	pending.delete(msg.id);
	if (cb) { cb(msg.result, msg.error); }
};

const send = (method, params = {}, timeoutMs = 15000) => new Promise((resolve, reject) => {
	const id = ++nextId;
	const timer = setTimeout(() => {
		pending.delete(id);
		reject(new Error(`Timeout CDP en ${method}`));
	}, timeoutMs);
	pending.set(id, (result, error) => {
		clearTimeout(timer);
		if (error) { reject(new Error(`CDP ${method}: ${error.message || JSON.stringify(error)}`)); }
		else { resolve(result); }
	});
	socket.send(JSON.stringify({ id, method, params }));
});

const ev = async (expression) => {
	const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
	if (r.exceptionDetails) {
		throw new Error(`Error JS: ${r.exceptionDetails.exception?.description || r.exceptionDetails.text}`);
	}
	return r.result?.value;
};

const clickPoint = async (x, y) => {
	await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
	await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 });
	await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 });
};

const clickExpr = async (expr, seconds = 6) => {
	const pos = await until('elemento para pulsar', seconds, () => ev(`(() => {
		const el = ${expr};
		if (!el) return null;
		const r = el.getBoundingClientRect();
		return r.width > 0 && r.height > 0 ? [r.x + r.width / 2, r.y + r.height / 2] : null;
	})()`), 150).catch(() => null);
	if (!pos) { return false; }
	await clickPoint(pos[0], pos[1]);
	return true;
};

const pressKey = async (key, code, vk, modifiers = 0) => {
	await send('Input.dispatchKeyEvent', { type: 'rawKeyDown', modifiers, windowsVirtualKeyCode: vk, key, code });
	await send('Input.dispatchKeyEvent', { type: 'keyUp', modifiers, windowsVirtualKeyCode: vk, key, code });
};

const hasOpenTab = (name) => ev(`(() => {
	const target = ${JSON.stringify(name.toLowerCase())};
	return [...document.querySelectorAll('.monaco-workbench [role="tab"]')].some((el) => {
		const r = el.getBoundingClientRect();
		if (r.width <= 0 || r.height <= 0) return false;
		const text = (el.textContent || '').toLowerCase();
		const label = (el.getAttribute('aria-label') || '').toLowerCase();
		return text.includes(target) || label.includes(target);
	});
})()`);

const openQuickOpenFile = async (relPath) => {
	const name = posix.basename(relPath.replaceAll('\\', '/'));
	const quickInputSelector = '.quick-input-widget .quick-input-box input.input';
	const isQuickOpenVisible = () => ev(`(() => {
		const el = document.querySelector(${JSON.stringify(quickInputSelector)});
		if (!el) return false;
		const r = el.getBoundingClientRect();
		return r.width > 0 && r.height > 0;
	})()`);

	for (let attempt = 0; attempt < 2; attempt++) {
		await clickExpr(`document.querySelector('.monaco-workbench')`, 3);
		await sleep(150);
		await pressKey('p', 'KeyP', 80, 2);
		const opened = await until('Quick Open', 4, isQuickOpenVisible, 150).catch(() => false);
		if (opened) { break; }
		if (attempt === 1) { throw new Error(`No se abrio Quick Open para ${relPath}`); }
	}

	const currentVal = await ev(`document.querySelector(${JSON.stringify(quickInputSelector)})?.value || ''`);
	if (currentVal) {
		await pressKey('a', 'KeyA', 65, 2);
		await pressKey('Backspace', 'Backspace', 8, 0);
	}
	await send('Input.insertText', { text: relPath });

	await until(`resultado Quick Open para ${name}`, 15, () => ev(`(() => {
		const target = ${JSON.stringify(name.toLowerCase())};
		return [...document.querySelectorAll('.quick-input-list .monaco-list-row')].some((row) => {
			const r = row.getBoundingClientRect();
			return r.width > 0 && r.height > 0 && (row.textContent || '').toLowerCase().includes(target);
		});
	})()`), 200);

	await sleep(300);
	await pressKey('Enter', 'Enter', 13, 0);
	await until(`pestana abierta ${name}`, 15, () => hasOpenTab(name), 200);
};

const collectExtensionIndicators = () => ev(`(() => {
	const ids = ${JSON.stringify(extIds)};
	const items = [...document.querySelectorAll('.monaco-workbench .part.statusbar .statusbar-item')]
		.filter((el) => {
			const r = el.getBoundingClientRect();
			return r.width > 0 && r.height > 0;
		});
	const found = [];
	for (const el of items) {
		const id = el.id || '';
		const idLower = id.toLowerCase();
		const label = (el.getAttribute('aria-label') || '').trim();
		const text = (el.textContent || '').trim();
		const matchedId = !idLower.startsWith('status.') && ids.find((ext) => idLower.includes(ext));
		if (matchedId) {
			found.push(matchedId);
			continue;
		}
		if (!idLower.startsWith('status.') && /\\b(python|eslint|prettier|gitlens)\\b/i.test(id + ' ' + label + ' ' + text)) {
			found.push(id || label || text);
		}
	}
	return [...new Set(found)];
})()`);

await send('Runtime.enable');
await send('Page.enable');

const capture = async () => {
	const { data } = await send('Page.captureScreenshot', { format: 'png' });
	writeFileSync(shotPath, Buffer.from(data, 'base64'));
};

try {
	await until('la interfaz lista', 90, () => ev(
		`!!document.querySelector('.monaco-workbench .part.statusbar .statusbar-item') && !document.getElementById('obsidium-splash')`
	));

	// Acepta la confianza de la carpeta (modal inicial o indicador de modo restringido).
	const trigger = await until('estado de confianza', 15, () => ev(`(() => {
		if ([...document.querySelectorAll('.monaco-button, a.monaco-text-button')].some(
			e => /Yes, I trust|Si, confio/i.test(e.textContent.trim()) && e.getBoundingClientRect().width > 0
		)) return 'modal';
		if ([...document.querySelectorAll('.statusbar-item')].some(
			e => /Restricted Mode|Modo restringido/i.test(e.textContent) && e.getBoundingClientRect().width > 0
		)) return 'statusbar';
		return false;
	})()`), 250).catch(() => 'none');

	let trusted = trigger === 'none';
	if (trigger === 'modal') {
		trusted = await clickExpr(
			`[...document.querySelectorAll('.monaco-button, a.monaco-text-button')].find(e => /Yes, I trust|Si, confio/i.test(e.textContent.trim()) && e.getBoundingClientRect().width > 0)`,
			5
		);
		await sleep(1500);
	}

	// Si sigue en modo restringido (o entro directo por la barra de estado), confia desde el editor de confianza.
	const stillRestricted = await ev(
		`[...document.querySelectorAll('.statusbar-item')].some(e => /Restricted Mode|Modo restringido/i.test(e.textContent) && e.getBoundingClientRect().width > 0)`
	);
	if (stillRestricted) {
		const opened = await clickExpr(
			`[...document.querySelectorAll('.statusbar-item a, .statusbar-item')].find(e => /Restricted Mode|Modo restringido/i.test(e.textContent) && e.getBoundingClientRect().width > 0)`,
			5
		);
		if (opened) {
			await sleep(800);
			trusted = await clickExpr(
				`[...document.querySelectorAll('.monaco-button, a.monaco-text-button, a.action-label')].find(e => /^Trust$|^Confiar$/i.test(e.textContent.trim()) && e.getBoundingClientRect().width > 0)`,
				6
			);
		}
	}

	await until('salida de modo restringido', 15, () => ev(
		`![...document.querySelectorAll('.statusbar-item')].some(e => /Restricted Mode|Modo restringido/i.test(e.textContent) && e.getBoundingClientRect().width > 0)`
	));

	// Espera a que terminen de arrancar las extensiones y se guarde la confianza en disco.
	await sleep(3000);

	const openedFiles = [];
	const indicators = new Set();
	if (files.length > 0) {
		const recordIndicators = async (ms) => {
			const deadline = Date.now() + ms;
			while (Date.now() < deadline) {
				for (const item of await collectExtensionIndicators().catch(() => [])) {
					indicators.add(item);
				}
				await sleep(500);
			}
		};

		for (const relPath of files) {
			const name = posix.basename(relPath.replaceAll('\\', '/'));
			if (shouldOpen) {
				await openQuickOpenFile(relPath);
			} else {
				await until(`pestana abierta ${name}`, 20, () => hasOpenTab(name), 200);
				await clickExpr(`[...document.querySelectorAll('.monaco-workbench [role="tab"]')].find((el) => {
					const r = el.getBoundingClientRect();
					if (r.width <= 0 || r.height <= 0) return false;
					const t = (el.textContent || '').toLowerCase();
					const l = (el.getAttribute('aria-label') || '').toLowerCase();
					return t.includes(${JSON.stringify(name.toLowerCase())}) || l.includes(${JSON.stringify(name.toLowerCase())});
				})`, 5);
			}
			openedFiles.push(name);
			await recordIndicators(5000);
		}

		// Espera extra hasta ver varias extensiones activas o agotar margen.
		const extraEnd = Date.now() + 12000;
		while (Date.now() < extraEnd && indicators.size < 2) {
			for (const item of await collectExtensionIndicators().catch(() => [])) {
				indicators.add(item);
			}
			await sleep(500);
		}

		for (const name of openedFiles) {
			if (!await hasOpenTab(name)) {
				throw new Error(`No quedo abierta la pestana de ${name}`);
			}
		}
		if (indicators.size === 0) {
			throw new Error('No se detectaron extensiones activadas en la barra de estado durante el calentamiento');
		}
	} else {
		await sleep(2000);
	}

	const renderer = await ev(`(() => {
		try {
			const gl = document.createElement('canvas').getContext('webgl2');
			if (!gl) return 'sin WebGL';
			const info = gl.getExtension('WEBGL_debug_renderer_info');
			return String(gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER) || 'desconocido');
		} catch (e) {
			return 'sin WebGL';
		}
	})()`);

	await capture();
	const out = files.length > 0
		? { trusted: Boolean(trusted), renderer, openedFiles, activatedExtensions: [...indicators] }
		: { trusted: Boolean(trusted), renderer };
	console.log(JSON.stringify(out));
} catch (error) {
	await capture().catch(() => {});
	throw error;
} finally {
	try { socket.close(); } catch {}
}
process.exit(0);
