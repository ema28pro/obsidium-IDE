// La parte de `@vscode/spdlog` que usa spdlogLog.ts, sin modulo nativo. De aqui salen los paneles de Output.
import { closeSync, fstatSync, mkdirSync, openSync, renameSync, rmSync, writeSync } from 'node:fs';
import { dirname, extname } from 'node:path';

const NAMES = ['trace', 'debug', 'info', 'warning', 'error', 'critical'];
const FLUSH_MS = 100;
const live = new Set();
process.on('exit', () => live.forEach(logger => logger.flush()));

class Logger {
	#file; #fd; #maxSize; #maxFiles; #size = 0; #level = 0; #raw = false; #pending = ''; #timer;

	constructor(file, maxSize, maxFiles) {
		this.#file = file;
		this.#maxSize = maxSize;
		this.#maxFiles = maxFiles;
		mkdirSync(dirname(file), { recursive: true });
		// El archivo existe desde el principio: el panel de Output lo abre antes del primer mensaje.
		this.#open();
		live.add(this);
	}

	// Queda abierto: abrirlo en cada volcado costaba mas que escribir.
	#open() {
		this.#fd = openSync(this.#file, 'a');
		this.#size = fstatSync(this.#fd).size;
	}

	#close() {
		if (this.#fd !== undefined) {
			closeSync(this.#fd);
			this.#fd = undefined;
		}
	}

	#write(level, message) {
		if (level < this.#level) {
			return;
		}
		this.#pending += this.#raw ? message : `${timestamp()} [${NAMES[level]}] ${message}\n`;
		this.#timer ??= setTimeout(() => this.flush(), FLUSH_MS);
	}

	trace(message) { this.#write(0, message); }
	debug(message) { this.#write(1, message); }
	info(message) { this.#write(2, message); }
	warn(message) { this.#write(3, message); }
	error(message) { this.#write(4, message); }
	critical(message) { this.#write(5, message); }
	getLevel() { return this.#level; }
	setLevel(level) { this.#level = level; }
	setPattern() { this.#raw = false; }
	clearFormatters() { this.#raw = true; }

	flush() {
		clearTimeout(this.#timer);
		this.#timer = undefined;
		const text = this.#pending;
		this.#pending = '';
		if (!text) {
			return;
		}
		const bytes = Buffer.from(text);
		try {
			if (this.#fd === undefined) {
				this.#open(); // Una rotacion fallida lo dejo cerrado.
			}
			if (this.#size > 0 && this.#size + bytes.length > this.#maxSize) {
				this.#rotate();
			}
			for (let written = 0; written < bytes.length;) {
				written += writeSync(this.#fd, bytes, written);
			}
			this.#size += bytes.length;
		} catch {
			// Un registro que no se puede escribir no debe tumbar el extension host.
		}
	}

	// `a.log` -> `a.1.log` -> `a.2.log`, como spdlog.
	#rotate() {
		const extension = extname(this.#file);
		const name = index => index ? `${this.#file.slice(0, this.#file.length - extension.length)}.${index}${extension}` : this.#file;
		this.#close();
		rmSync(name(this.#maxFiles - 1), { force: true });
		for (let index = this.#maxFiles - 1; index > 0; index--) {
			try {
				renameSync(name(index - 1), name(index));
			} catch (error) {
				if (error.code !== 'ENOENT') {
					throw error;
				}
			}
		}
		this.#open();
	}

	drop() {
		this.flush();
		this.#close();
		live.delete(this);
	}
}

function timestamp() {
	const now = new Date();
	return new Date(now.getTime() - now.getTimezoneOffset() * 60000).toISOString().slice(0, 23).replace('T', ' ');
}

export function setFlushOn() { }
export async function createAsyncRotatingLogger(_name, file, maxSize, maxFiles) {
	return new Logger(file, maxSize, maxFiles);
}
