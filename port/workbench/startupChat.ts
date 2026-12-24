// Decision inicial de carga del bloque de chat antes de crear el workbench.

import { mainWindow } from 'vs/base/browser/window.js';
import type { IProductConfiguration } from 'vs/base/common/product.js';

export const COPILOT_MODE_SETTING = 'obsidium.copilot.mode';
export type CopilotMode = 'full' | 'completionsOnly';

// 'true' si al arrancar no hace falta el chat: IA apagada o Copilot solo con autocompletado.
export const CHAT_DISABLE_AI_LOCALSTORAGE_KEY = 'obsidium.chat.disableAIFeatures';

type ObsidiumChatGlobal = typeof globalThis & {
	__OBSIDIUM_CHAT_ENABLED__?: boolean;
};

export function isChatStartupEnabled(
	productConfig: Partial<IProductConfiguration> | undefined,
	defaultProduct: IProductConfiguration,
): boolean {
	const hasDefaultChatAgent = Boolean(
		productConfig && 'defaultChatAgent' in productConfig
			? productConfig.defaultChatAgent
			: defaultProduct.defaultChatAgent,
	);
	if (!hasDefaultChatAgent) {
		return false;
	}
	try {
		return mainWindow.localStorage.getItem(CHAT_DISABLE_AI_LOCALSTORAGE_KEY) !== 'true';
	} catch {
		return true;
	}
}

export function setChatStartupFlag(enabled: boolean): void {
	(globalThis as ObsidiumChatGlobal).__OBSIDIUM_CHAT_ENABLED__ = enabled;
}

export function wasChatLoadedAtStartup(): boolean | undefined {
	return (globalThis as ObsidiumChatGlobal).__OBSIDIUM_CHAT_ENABLED__;
}

export function showChatChunkLoadError(doc: Document, error: unknown): void {
	console.error('[obsidium] error cargando el modulo de chat:', error);
	const body = doc.body;
	if (!body) {
		return;
	}
	body.textContent = '';
	const container = doc.createElement('div');
	container.style.cssText = 'display:flex;flex-direction:column;align-items:center;justify-content:center;height:100vh;margin:0;padding:24px;box-sizing:border-box;background:#1e1e1e;color:#cccccc;font-family:system-ui,sans-serif;text-align:center;';

	const title = doc.createElement('h2');
	title.textContent = 'Obsidium could not load chat module';
	title.style.cssText = 'margin:0 0 8px;font-size:18px;font-weight:600;color:#ffffff;';

	const detail = doc.createElement('p');
	detail.textContent = error instanceof Error ? error.message : String(error);
	detail.style.cssText = 'margin:0 0 16px;font-size:13px;max-width:560px;word-break:break-word;color:#bbbbbb;';

	const button = doc.createElement('button');
	button.textContent = 'Reload';
	button.style.cssText = 'padding:6px 14px;font-size:13px;border:none;border-radius:4px;background:#0e639c;color:#ffffff;cursor:pointer;';
	button.addEventListener('click', () => doc.defaultView?.location.reload());

	container.append(title, detail, button);
	body.appendChild(container);
}
