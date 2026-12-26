// Boton de Source Control que escribe el mensaje de commit con Claude Code o Antigravity. Si ademas esta Copilot, VS Code deja elegir.
// Los cambios los lee y la IA la llama el servidor de Obsidium (commit_message.rs).
import { randomUUID } from 'node:crypto';
import { CancellationToken, commands, env, ExtensionContext, extensions, Uri, window } from 'vscode';

/** En bytes; un token son unos cuatro. Con mas no se ofrece mandarlo todo. */
const TOO_LARGE = 400_000;

const providers = [
	{ id: 'claude', name: 'Claude Code', extension: 'Anthropic.claude-code' },
	{ id: 'antigravity', name: 'Antigravity', extension: 'Google.google-antigravity' },
] as const;
type Provider = typeof providers[number];

interface Large {
	readonly status: 'large';
	readonly files: number;
	/** Lo que ocupa cada opcion. */
	readonly size: number;
	readonly summary: number;
	readonly part: number;
}
type Answer = Large | { readonly status: 'missing' } | { readonly status: 'empty'; readonly omitted: number } | { readonly status: 'done'; readonly message: string };

const server = <T>(method: string, arg: unknown) => commands.executeCommand<T>('_obsidium.commitMessage', method, arg);
const claudeExtension = () => extensions.getExtension('Anthropic.claude-code')?.extensionPath;

/** Lo ultimo que se genero en cada repositorio: al pulsar otra vez no es un borrador del usuario. */
const generated = new Map<string, string>();

const spanish = env.language.toLowerCase().startsWith('es');
const text = (en: string, es: string) => spanish ? es : en;

export function activate(context: ExtensionContext): void {
	const detect = async () => {
		const found = await server<Record<string, boolean>>('find', { claudeExtension: claudeExtension() });
		for (const { id, extension } of providers) {
			commands.executeCommand('setContext', `obsidium.commitMessage.${id}`, found[id] || !!extensions.getExtension(extension));
		}
	};
	void detect();
	context.subscriptions.push(extensions.onDidChange(detect));
	for (const provider of providers) {
		context.subscriptions.push(commands.registerCommand(`obsidium.commitMessage.${provider.id}`, async (root: Uri, _groups: unknown, token: CancellationToken) => {
			try {
				await generate(provider, root, token);
			} catch (error) {
				if (!token.isCancellationRequested) {
					window.showErrorMessage(`${provider.name}: ${error instanceof Error ? error.message : error}`);
				}
			}
		}));
	}
}

async function generate(provider: Provider, root: Uri, token: CancellationToken): Promise<void> {
	const git = extensions.getExtension('vscode.git')?.exports.getAPI(1);
	const repository = git?.getRepository(root);
	if (!repository) {
		return;
	}
	const draft: string = repository.inputBox.value;
	const id = randomUUID();
	const ask = (send?: string) => server<Answer>('generate', {
		id, send, spanish, provider: provider.id, claudeExtension: claudeExtension(), git: git.git.path, root: repository.rootUri.fsPath,
		draft: draft === generated.get(root.toString()) ? undefined : draft,
	});
	const cancel = token.onCancellationRequested(() => server('cancel', id));
	try {
		let answer = await ask();
		if (answer.status === 'large') {
			const send = await choose(answer);
			if (!send || token.isCancellationRequested) {
				return;
			}
			answer = await ask(send);
		}
		if (answer.status === 'missing') { // Su extension lo descarga al usarla por primera vez.
			window.showInformationMessage(text(`${provider.name} is not ready yet. Open its panel, sign in and try again when it finishes downloading.`,
				`${provider.name} aún no está listo. Abre su panel, inicia sesión y prueba otra vez cuando termine de descargarse.`));
		} else if (answer.status === 'empty') {
			window.showInformationMessage(answer.omitted
				? text('Only files that may contain passwords changed, such as .env. They are not sent: write the message yourself.', 'Solo cambiaron archivos que pueden llevar contraseñas, como .env. No se envían: escribe tú el mensaje.')
				: text('There are no changes to describe.', 'No hay cambios que describir.'));
		} else if (answer.status === 'done' && answer.message && !token.isCancellationRequested && repository.inputBox.value === draft) {
			// Si mientras tanto se ha escrito otra cosa, manda lo escrito.
			repository.inputBox.value = answer.message;
			generated.set(root.toString(), answer.message);
		}
	} finally {
		cancel.dispose();
	}
}

/** Con demasiados cambios se pregunta antes de gastar la cuota. */
async function choose({ files, size, summary, part }: Large): Promise<string | undefined> {
	const tokens = (bytes: number) => text(`about ${Math.ceil(bytes / 4000)}k tokens`, `unos ${Math.ceil(bytes / 4000)} mil tokens`);
	const options = [
		{ label: text('Only a summary', 'Solo un resumen'), description: tokens(summary), detail: text('File names and how many lines changed.', 'Nombres de archivo y cuántas líneas cambiaron.'), send: 'summary' },
		{ label: text('Part of each file', 'Un trozo de cada archivo'), description: tokens(part), detail: text('The beginning of the changes in each file.', 'El principio de los cambios de cada archivo.'), send: 'part' },
	];
	if (size <= TOO_LARGE) {
		options.push({ label: text('Everything', 'Todo'), description: tokens(size), detail: text('Better message, but it uses more of your quota.', 'Mejor mensaje, pero gasta más de tu cuota.'), send: 'all' });
	}
	const picked = await window.showQuickPick(options, {
		title: text(`Too many changes: ${files} files, ${tokens(size)}`, `Hay muchos cambios: ${files} archivos, ${tokens(size)}`),
		placeHolder: text('What do you want to send?', '¿Qué quieres enviar?'),
	});
	return picked?.send;
}
