// La ventana no tiene barra de Windows: el workbench dibuja la suya como en una PWA con
// `windowControlsOverlay`, y aqui se ponen los botones en el hueco que deja.
(() => {
	const BUTTONS = 138, HEIGHT = 35;
	const overlay = Object.assign(new EventTarget(), {
		visible: true,
		getTitlebarAreaRect: () => new DOMRect(0, 0, innerWidth - BUTTONS, HEIGHT),
	});
	Object.defineProperty(navigator, 'windowControlsOverlay', { value: overlay });
	const call = command => window.__TAURI_INTERNALS__.invoke(`plugin:window|${command}`, { label: 'workbench' });

	const observer = new MutationObserver(() => {
		const container = document.querySelector('.part.titlebar .titlebar-right .window-controls-container');
		if (!container) {
			return;
		}
		observer.disconnect();
		container.style.width = `${BUTTONS}px`;
		const add = (name, icon, command) => {
			const button = document.createElement('div');
			button.className = `window-icon window-${name} codicon codicon-chrome-${icon}`;
			button.addEventListener('click', () => call(command));
			container.append(button);
			return button;
		};
		add('minimize', 'minimize', 'minimize');
		const maximize = add('max-restore', 'maximize', 'toggle_maximize');
		add('close', 'close', 'close');
		const update = async () => {
			const maximized = await call('is_maximized');
			maximize.classList.toggle('codicon-chrome-restore', maximized);
			maximize.classList.toggle('codicon-chrome-maximize', !maximized);
		};
		addEventListener('resize', update);
		update();
	});
	observer.observe(document, { childList: true, subtree: true });
})();
