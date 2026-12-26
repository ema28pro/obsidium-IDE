// Boton de Source Control que escribe el mensaje de commit con Claude Code o Antigravity. Si ademas esta Copilot, VS Code deja elegir.
import { CancellationToken, commands, env, ExtensionContext, extensions, Uri, window } from 'vscode';
import { Changes, readChanges, trim } from './changes';
import { Provider, providers } from './providers';

// En caracteres; un token son unos cuatro.
const LARGE = 60_000;
const TOO_LARGE = 400_000;

/** Lo ultimo que se genero en cada repositorio: al pulsar otra vez no es un borrador del usuario. */
const generated = new Map<string, string>();

const spanish = env.language.toLowerCase().startsWith('es');
const text = (en: string, es: string) => spanish ? es : en;

export function activate(context: ExtensionContext): void {
	const detect = () => providers.forEach(provider => commands.executeCommand('setContext', `obsidium.commitMessage.${provider.id}`, !!(extensions.getExtension(provider.extension) || provider.find())));
	detect();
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
	const exe = provider.find();
	if (!repository) {
		return;
	}
	if (!exe) { // Su extension lo descarga al usarla por primera vez.
		window.showInformationMessage(text(`${provider.name} is not ready yet. Open its panel, sign in and try again when it finishes downloading.`,
			`${provider.name} aún no está listo. Abre su panel, inicia sesión y prueba otra vez cuando termine de descargarse.`));
		return;
	}
	const changes = await readChanges(git.git.path, repository.rootUri.fsPath);
	if (!changes.files.length) {
		window.showInformationMessage(changes.omitted
			? text('Only files that may contain passwords changed, such as .env. They are not sent: write the message yourself.', 'Solo cambiaron archivos que pueden llevar contraseñas, como .env. No se envían: escribe tú el mensaje.')
			: text('There are no changes to describe.', 'No hay cambios que describir.'));
		return;
	}
	const content = changes.size > LARGE ? await choose(changes) : changes.files.join('');
	if (content === undefined || token.isCancellationRequested) {
		return;
	}
	const draft: string = repository.inputBox.value;
	const message = (await provider.ask(exe, [
		changes.recent ? `Follow the language and style of the recent commits:\n${changes.recent}` : `Write it in ${text('English', 'Spanish')}.`,
		draft.trim() && draft !== generated.get(root.toString()) && `The author already wrote this; keep its intent:\n${draft}`,
		`<changes>\n${content}\n</changes>`,
	].filter(Boolean).join('\n\n'), token)).trim().replace(/^```\w*\n([\s\S]*?)\n```$/, '$1').trim();
	// Si mientras tanto se ha escrito otra cosa, manda lo escrito.
	if (message && !token.isCancellationRequested && repository.inputBox.value === draft) {
		repository.inputBox.value = message;
		generated.set(root.toString(), message);
	}
}

/** Con demasiados cambios se pregunta antes de gastar la cuota. */
async function choose(changes: Changes): Promise<string | undefined> {
	const tokens = (characters: number) => text(`about ${Math.ceil(characters / 4000)}k tokens`, `unos ${Math.ceil(characters / 4000)} mil tokens`);
	const summary = changes.summary.slice(0, LARGE);
	const part = trim(changes.files, LARGE);
	const options = [
		{ label: text('Only a summary', 'Solo un resumen'), description: tokens(summary.length), detail: text('File names and how many lines changed.', 'Nombres de archivo y cuántas líneas cambiaron.'), content: summary },
		{ label: text('Part of each file', 'Un trozo de cada archivo'), description: tokens(part.length), detail: text('The beginning of the changes in each file.', 'El principio de los cambios de cada archivo.'), content: part },
	];
	if (changes.size <= TOO_LARGE) {
		options.push({ label: text('Everything', 'Todo'), description: tokens(changes.size), detail: text('Better message, but it uses more of your quota.', 'Mejor mensaje, pero gasta más de tu cuota.'), content: changes.files.join('') });
	}
	const picked = await window.showQuickPick(options, {
		title: text(`Too many changes: ${changes.files.length} files, ${tokens(changes.size)}`, `Hay muchos cambios: ${changes.files.length} archivos, ${tokens(changes.size)}`),
		placeHolder: text('What do you want to send?', '¿Qué quieres enviar?'),
	});
	return picked?.content;
}
