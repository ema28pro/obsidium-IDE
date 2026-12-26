// Bun ignora `--max-old-space-size`: aqui se hace cumplir para el servidor de TypeScript, con un Job Object de Windows.
// Lo vigila el sistema: sin hilo ni temporizador. Al pasarse, Bun se cierra diciendo que no queda memoria, y
// `build-extensions.mjs` ensena a la extension a reconocerlo: avisa y ofrece subir `js/ts.tsserver.maxMemory`.
const asked = Number(process.execArgv.join(' ').match(/--max-old-space-size=(\d+)/)?.[1]);
if (process.versions.bun && process.platform === 'win32' && asked > 0) {
	// Con el mismo proyecto Bun ocupa el doble que VS Code: el doble de tope, sin pasar de media RAM ni bajar de lo pedido.
	const halfRam = Math.floor(require('node:os').totalmem() / 1048576 / 2);
	const memoryLimitMB = Math.max(asked, Math.min(asked * 2, halfRam));
	try {
		const { dlopen, ptr } = require('bun:ffi');
		const { symbols: kernel32 } = dlopen('kernel32.dll', {
			CreateJobObjectW: { args: ['ptr', 'ptr'], returns: 'ptr' },
			SetInformationJobObject: { args: ['ptr', 'i32', 'ptr', 'u32'], returns: 'i32' },
			AssignProcessToJobObject: { args: ['ptr', 'ptr'], returns: 'i32' },
			GetCurrentProcess: { args: [], returns: 'ptr' },
		});
		const limits = Buffer.alloc(144); // JOBOBJECT_EXTENDED_LIMIT_INFORMATION en 64 bits.
		limits.writeUInt32LE(0x100 | 0x1000, 16); // LimitFlags: PROCESS_MEMORY | SILENT_BREAKAWAY_OK, los hijos van sin tope.
		limits.writeBigUInt64LE(BigInt(memoryLimitMB) * 1048576n, 112); // ProcessMemoryLimit
		// El job queda abierto a proposito: dura lo que el proceso.
		const job = kernel32.CreateJobObjectW(null, null);
		if (!job || !kernel32.SetInformationJobObject(job, 9, ptr(limits), limits.length) || !kernel32.AssignProcessToJobObject(job, kernel32.GetCurrentProcess())) {
			throw new Error('Windows no acepto el limite');
		}
	} catch (error) {
		console.error('[obsidium] servidor de TypeScript sin limite de memoria:', error);
	}
}
