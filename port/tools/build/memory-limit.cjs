// Bun ignora `--max-old-space-size`: aqui se hace cumplir para el servidor de TypeScript.
// Vigila desde otro hilo, porque al cargar un proyecto el principal pasa segundos sin atender temporizadores.
// El mensaje es el de V8: la extension lo reconoce, avisa y ofrece subir `js/ts.tsserver.maxMemory`.
const { Worker, isMainThread, workerData } = require('node:worker_threads');

if (process.versions.bun && isMainThread) {
	const asked = Number(process.execArgv.join(' ').match(/--max-old-space-size=(\d+)/)?.[1]);
	if (asked > 0) {
		// Con el mismo proyecto Bun ocupa el doble que VS Code: el doble de tope, sin pasar de media RAM ni bajar de lo pedido.
		const halfRam = Math.floor(require('node:os').totalmem() / 1048576 / 2);
		const memoryLimitMB = Math.max(asked, Math.min(asked * 2, halfRam));
		new Worker(__filename, { workerData: { memoryLimitMB } }).unref();
	}
} else if (workerData?.memoryLimitMB) {
	const limit = workerData.memoryLimitMB;
	setInterval(() => {
		if (process.memoryUsage.rss() / 1048576 > limit) {
			require('node:fs').writeSync(2, `FATAL ERROR: Reached heap limit (${limit} MB) - JavaScript heap out of memory\n`);
			process.kill(process.pid, 'SIGKILL');
		}
	}, 500);
}
