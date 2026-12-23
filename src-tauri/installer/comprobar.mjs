// Se conecta al Obsidium recien instalado y comprueba que la interfaz termina de cargar; guarda una captura.
// Las maquinas de GitHub no tienen tarjeta grafica: tambien sirve de prueba del dibujo por procesador.
// Uso: bun|node comprobar.mjs <puerto> <captura.png> [tabSizeImportado]
import { writeFileSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';
const [port, shot, expectedTabSize] = process.argv.slice(2);
const until = async (what, seconds, get) => {
	for (const end = Date.now() + seconds * 1000; Date.now() < end; await sleep(250)) {
		const value = await get().catch(() => undefined);
		if (value) { return value; }
	}
	throw new Error(`No llego a tiempo: ${what}`);
};
const start = Date.now();
const page = await until('la ventana', 60, async () => (await (await fetch(`http://127.0.0.1:${port}/json`)).json())
	.find(target => target.type === 'page' && target.url.startsWith('http://127.0.0.1')));
const socket = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((done, fail) => { socket.onopen = done; socket.onerror = fail; });
const pending = new Map();
let id = 0;
socket.onmessage = ({ data }) => { const message = JSON.parse(data); pending.get(message.id)?.(message.result); pending.delete(message.id); };
const send = (method, params) => new Promise(done => { pending.set(++id, done); socket.send(JSON.stringify({ id, method, params })); });
const run = async expression => (await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true })).result.value;
const capture = async () => writeFileSync(shot, Buffer.from((await send('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
try {
	await until('la interfaz', 90, () => run(`!!document.querySelector('.part.statusbar .statusbar-item') && !document.getElementById('obsidium-splash')`));
} catch (error) {
	await capture();
	throw error;
}
const ready = Date.now() - start;
if (expectedTabSize) {
	await until('ajustes importados', 60, () => run(`new Promise((resolve, reject) => {
		const req = indexedDB.open('vscode-web-db');
		req.onerror = () => reject(req.error);
		req.onsuccess = () => {
			const db = req.result;
			if (!db.objectStoreNames.contains('vscode-userdata-store')) { db.close(); return resolve(false); }
			const tx = db.transaction('vscode-userdata-store', 'readonly');
			const get = tx.objectStore('vscode-userdata-store').get('/User/settings.json');
			get.onerror = () => { db.close(); reject(get.error); };
			get.onsuccess = () => {
				const val = get.result;
				db.close();
				const text = typeof val === 'string' ? val : val instanceof Uint8Array ? new TextDecoder().decode(val) : '';
				try { resolve(JSON.parse(text)['editor.tabSize'] === ${Number(expectedTabSize)}); }
				catch { resolve(false); }
			};
		};
	})`));
}
await sleep(8000);
const drawing = await run(`(async () => {
	const gl = document.createElement('canvas').getContext('webgl2'), info = gl?.getExtension('WEBGL_debug_renderer_info');
	const times = []; let last = performance.now();
	for (let i = 0; i < 90; i++) { await new Promise(requestAnimationFrame); const now = performance.now(); times.push(now - last); last = now; }
	times.sort((a, b) => a - b);
	return 'Dibuja con: ' + (gl ? gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER) : 'sin WebGL') + '; ' + times[45].toFixed(1) + ' ms por fotograma';
})()`);
// Como aviso de GitHub, para verlo sin abrir el registro.
console.log(`::notice title=Obsidium instalado::Interfaz lista ${ready} ms despues de arrancar las extensiones. ${drawing}`);
await capture();
process.exit(0);
