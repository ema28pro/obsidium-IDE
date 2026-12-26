// Sustituye `fileDialogService.ts` en tiempo de empaquetado para usar los dialogos nativos
// de Windows via Tauri/rfd cuando el workbench corre dentro de Obsidium.

import { localize } from 'vs/nls.js';
import { URI } from 'vs/base/common/uri.js';
import { basename, dirname } from 'vs/base/common/resources.js';
import { Schemas } from 'vs/base/common/network.js';
import { InstantiationType, registerSingleton } from 'vs/platform/instantiation/common/extensions.js';
import {
	FileFilter,
	IFileDialogService,
	IOpenDialogOptions,
	IPickAndOpenOptions,
	ISaveDialogOptions,
} from 'vs/platform/dialogs/common/dialogs.js';
import { WORKSPACE_EXTENSION } from 'vs/platform/workspace/common/workspace.js';
import { EditorOpenSource } from 'vs/platform/editor/common/editor.js';
import { AbstractFileDialogService } from 'vs/workbench/services/dialogs/browser/abstractFileDialogService.js';

type TauriInternals = {
	invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T>;
};

function tauriInternals(): TauriInternals | undefined {
	return (window as unknown as { __TAURI_INTERNALS__?: TauriInternals }).__TAURI_INTERNALS__;
}

function serializeFilters(filters?: FileFilter[]): Array<{ name: string; extensions: string[] }> {
	if (!filters?.length) {
		return [];
	}
	return filters
		.filter(f => f.name && f.extensions?.length)
		.map(f => ({
			name: f.name,
			extensions: f.extensions.filter(ext => ext.length > 0),
		}))
		.filter(f => f.extensions.length > 0);
}

export class FileDialogService extends AbstractFileDialogService implements IFileDialogService {

	private canUseNative(): boolean {
		return Boolean(tauriInternals() && this.environmentService.remoteAuthority);
	}

	private toRemoteUri(uriPath: string): URI {
		return URI.from({
			scheme: Schemas.vscodeRemote,
			authority: this.environmentService.remoteAuthority!,
			path: uriPath,
		});
	}

	private async nativeOpen(args: {
		title?: string;
		directory: boolean;
		multiple: boolean;
		remember?: boolean;
		defaultUri?: URI;
		filters?: FileFilter[];
	}): Promise<URI[] | undefined> {
		const internals = tauriInternals();
		if (!internals || !this.environmentService.remoteAuthority) {
			return undefined;
		}
		const paths = await internals.invoke<string[] | null>('plugin:workbench|pick_open', {
			args: {
				title: args.title,
				directory: args.directory,
				multiple: args.multiple,
				remember: args.remember ?? false,
				defaultDir: args.defaultUri?.path,
				filters: serializeFilters(args.filters),
			},
		});
		if (!paths || paths.length === 0) {
			return undefined;
		}
		return paths.map(p => this.toRemoteUri(p));
	}

	private async nativeSave(args: {
		title?: string;
		defaultUri?: URI;
		filters?: FileFilter[];
	}): Promise<URI | undefined> {
		const internals = tauriInternals();
		if (!internals || !this.environmentService.remoteAuthority) {
			return undefined;
		}
		let defaultDir: string | undefined;
		let defaultName: string | undefined;
		if (args.defaultUri) {
			const base = basename(args.defaultUri);
			if (args.defaultUri.scheme === Schemas.untitled) {
				defaultName = base;
				defaultDir = (await this.defaultFilePath(Schemas.vscodeRemote)).path;
			} else if (base && base !== '/') {
				defaultName = base;
				defaultDir = dirname(args.defaultUri).path;
			} else {
				defaultDir = args.defaultUri.path;
			}
		}
		const picked = await internals.invoke<string | null>('plugin:workbench|pick_save', {
			args: {
				title: args.title,
				defaultDir,
				defaultName,
				filters: serializeFilters(args.filters),
			},
		});
		return picked ? this.toRemoteUri(picked) : undefined;
	}

	async pickFileFolderAndOpen(options: IPickAndOpenOptions): Promise<void> {
		if (!this.canUseNative()) {
			const schema = this.getFileSystemSchema(options);
			if (!options.defaultUri) {
				options.defaultUri = await this.defaultFilePath(schema);
			}
			return super.pickFileFolderAndOpenSimplified(schema, options, false);
		}
		// Windows no tiene un dialogo para archivos y carpetas a la vez: como VS Code, el de carpetas.
		return this.pickFolderAndOpen(options);
	}

	async pickFileAndOpen(options: IPickAndOpenOptions): Promise<void> {
		const schema = this.getFileSystemSchema(options);
		if (!options.defaultUri) {
			options.defaultUri = await this.defaultFilePath(schema);
		}
		if (!this.canUseNative()) {
			return super.pickFileAndOpenSimplified(schema, options, false);
		}
		const uris = await this.nativeOpen({
			title: localize('openFile.title', 'Open File'),
			directory: false,
			multiple: true,
			defaultUri: options.defaultUri,
		});
		if (!uris?.length) {
			return;
		}
		for (const uri of uris) {
			this.addFileToRecentlyOpened(uri);
		}
		if (options.forceNewWindow) {
			await this.hostService.openWindow(
				uris.map(fileUri => ({ fileUri })),
				{ forceNewWindow: true, remoteAuthority: options.remoteAuthority },
			);
		} else {
			await this.editorService.openEditors(
				uris.map(resource => ({ resource, options: { source: EditorOpenSource.USER, pinned: true } })),
				undefined,
				{ validateTrust: true },
			);
		}
	}

	async pickFolderAndOpen(options: IPickAndOpenOptions): Promise<void> {
		const schema = this.getFileSystemSchema(options);
		const remember = !options.defaultUri;
		if (!options.defaultUri) {
			options.defaultUri = await this.defaultFolderPath(schema);
		}
		if (!this.canUseNative()) {
			return super.pickFolderAndOpenSimplified(schema, options);
		}
		const uris = await this.nativeOpen({
			title: localize('openFolder.title', 'Open Folder'),
			directory: true,
			multiple: false,
			remember,
			defaultUri: options.defaultUri,
		});
		const uri = uris?.[0];
		if (!uri) {
			return;
		}
		await this.hostService.openWindow([{ folderUri: uri }], {
			forceNewWindow: options.forceNewWindow,
			remoteAuthority: options.remoteAuthority,
		});
	}

	async pickWorkspaceAndOpen(options: IPickAndOpenOptions): Promise<void> {
		options.availableFileSystems = this.getWorkspaceAvailableFileSystems(options);
		const schema = this.getFileSystemSchema(options);
		if (!options.defaultUri) {
			options.defaultUri = await this.defaultWorkspacePath(schema);
		}
		if (!this.canUseNative()) {
			return super.pickWorkspaceAndOpenSimplified(schema, options);
		}
		const uris = await this.nativeOpen({
			title: localize('openWorkspace.title', 'Open Workspace from File'),
			directory: false,
			multiple: false,
			defaultUri: options.defaultUri,
			filters: [{ name: localize('filterName.workspace', 'Workspace'), extensions: [WORKSPACE_EXTENSION] }],
		});
		const uri = uris?.[0];
		if (!uri) {
			return;
		}
		await this.hostService.openWindow([{ workspaceUri: uri }], {
			forceNewWindow: options.forceNewWindow,
			remoteAuthority: options.remoteAuthority,
		});
	}

	async pickFileToSave(defaultUri: URI, availableFileSystems?: string[]): Promise<URI | undefined> {
		const schema = this.getFileSystemSchema({ defaultUri, availableFileSystems });
		const options = this.getPickFileToSaveDialogOptions(defaultUri, availableFileSystems);
		if (!this.canUseNative()) {
			return super.pickFileToSaveSimplified(schema, options);
		}
		const uri = await this.nativeSave({
			title: localize('saveFileAs.title', 'Save As'),
			defaultUri: options.defaultUri,
			filters: options.filters,
		});
		if (uri) {
			this.addFileToRecentlyOpened(uri);
		}
		return uri;
	}

	async showSaveDialog(options: ISaveDialogOptions): Promise<URI | undefined> {
		const schema = this.getFileSystemSchema(options);
		if (!this.canUseNative()) {
			return super.showSaveDialogSimplified(schema, options);
		}
		return this.nativeSave({
			title: options.title,
			defaultUri: options.defaultUri,
			filters: options.filters,
		});
	}

	async showOpenDialog(options: IOpenDialogOptions): Promise<URI[] | undefined> {
		const schema = this.getFileSystemSchema(options);
		if (!this.canUseNative()) {
			return super.showOpenDialogSimplified(schema, options);
		}
		// Si se piden archivos y carpetas, VS Code muestra en Windows el de carpetas (vscode.d.ts, OpenDialogOptions).
		const directory = Boolean(options.canSelectFolders);
		return this.nativeOpen({
			title: options.title,
			directory,
			multiple: Boolean(options.canSelectMany),
			defaultUri: options.defaultUri,
			filters: options.filters,
		});
	}
}

registerSingleton(IFileDialogService, FileDialogService, InstantiationType.Delayed);
