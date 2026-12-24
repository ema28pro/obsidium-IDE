// Lee package.json sin abrirlo como documento: abrirlo activa las extensiones de JSON y su proceso.
import { Position, TextDocument, Uri, workspace } from 'vscode';

export type ScriptSource = Pick<TextDocument, 'getText' | 'positionAt' | 'uri'>;

export async function readScriptSource(uri: Uri): Promise<ScriptSource> {
	const open = workspace.textDocuments.find(document => document.uri.toString() === uri.toString());
	if (open) {
		return open;
	}
	const bytes = await workspace.fs.readFile(uri);
	let text: string;
	try {
		// TextDecoder quita el BOM, como hace el editor.
		text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
	} catch {
		// Si no es UTF-8, que lo descodifique el editor.
		return workspace.openTextDocument(uri);
	}
	return scriptSourceFromText(uri, text);
}

// Mismas lineas, fin de linea y posiciones que un documento del extension host.
function scriptSourceFromText(uri: Uri, text: string): ScriptSource {
	const crlf = text.split('\r\n').length - 1;
	const lf = text.split('\n').length - 1 - crlf;
	const cr = text.split('\r').length - 1 - crlf;
	const total = crlf + lf + cr;
	const eol = total > 0 && cr + crlf > total / 2 ? '\r\n' : '\n';
	const lines = text.split(/\r\n|\r|\n/);
	const value = lines.join(eol);
	const starts: number[] = [];
	let offset = 0;
	for (const line of lines) {
		starts.push(offset);
		offset += line.length + eol.length;
	}
	return {
		uri,
		getText: () => value,
		positionAt: (at: number) => {
			const target = Math.max(0, Math.floor(at));
			let low = 0;
			let high = starts.length - 1;
			while (low < high) {
				const mid = (low + high + 1) >> 1;
				if (starts[mid] <= target) {
					low = mid;
				} else {
					high = mid - 1;
				}
			}
			return new Position(low, Math.min(target - starts[low], lines[low].length));
		},
	};
}
