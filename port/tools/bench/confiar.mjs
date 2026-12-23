// Se conecta por CDP durante el calentamiento para confiar en la carpeta,
// leer el tipo de renderizador WebGL y guardar una captura de pantalla.
// Uso: bun|node confiar.mjs <puerto> <captura.png>
import { writeFileSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';

const [port, shotPath] = process.argv.slice(2);
if (!port || !shotPath) {
	throw new Error('Uso: confiar.mjs <puerto> <captura.png>');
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
	await sleep(5000);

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
	console.log(JSON.stringify({ trusted: Boolean(trusted), renderer }));
} catch (error) {
	await capture().catch(() => {});
	throw error;
} finally {
	try { socket.close(); } catch {}
}
process.exit(0);
