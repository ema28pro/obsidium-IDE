// Rastrea la posicion del boton maximizar (.window-max-restore) y la envia a Rust
// para colocar el HWND transparente que activa Windows 11 Snap Layouts (HTMAXBUTTON).
(() => {
	// WebView2 tambien lo ejecuta dentro de los iframes: los paneles de extensiones no son la ventana.
	if (window !== window.top) {
		return;
	}
	const BUTTON_SELECTOR = '.part.titlebar .titlebar-right .window-controls-container .window-max-restore';
	const STYLE_ID = 'obsidium-snap-layout-style';

	// Como el HWND nativo intercepta el raton sobre el boton maximizar, replicamos
	// los estilos de hover/active de VS Code (titlebarpart.css) desde Rust.
	const CSS = `
		.monaco-workbench .part.titlebar .window-controls-container > .window-icon.window-max-restore.obsidium-snap-hover {
			background-color: rgba(255, 255, 255, 0.1);
		}
		.monaco-workbench .part.titlebar .window-controls-container > .window-icon.window-max-restore.obsidium-snap-active {
			background-color: rgba(255, 255, 255, 0.16);
		}
		.monaco-workbench .part.titlebar.light .window-controls-container > .window-icon.window-max-restore.obsidium-snap-hover,
		.monaco-workbench:is(.vs, .hc-light) .part.titlebar .window-controls-container > .window-icon.window-max-restore.obsidium-snap-hover {
			background-color: rgba(0, 0, 0, 0.1);
		}
		.monaco-workbench .part.titlebar.light .window-controls-container > .window-icon.window-max-restore.obsidium-snap-active,
		.monaco-workbench:is(.vs, .hc-light) .part.titlebar .window-controls-container > .window-icon.window-max-restore.obsidium-snap-active {
			background-color: rgba(0, 0, 0, 0.16);
		}
	`;

	const ensureStyle = () => {
		if (document.getElementById(STYLE_ID)) {
			return true;
		}
		const host = document.head || document.documentElement;
		if (!host) {
			return false;
		}
		const style = document.createElement('style');
		style.id = STYLE_ID;
		style.textContent = CSS;
		host.appendChild(style);
		return true;
	};

	if (!ensureStyle()) {
		document.addEventListener('DOMContentLoaded', ensureStyle, { once: true });
	}

	let currentButton = null;
	let resizeObserver = null;
	let rafId = 0;
	let lastPayloadKey = '';

	// Hook llamado desde Rust (snap.rs) cuando cambia el estado hover/pressed del overlay.
	window.__OBSIDIUM_SNAP_SET_STATE__ = (hovered, pressed) => {
		const btn = (currentButton && currentButton.isConnected)
			? currentButton
			: document.querySelector(BUTTON_SELECTOR);
		if (!btn) {
			return;
		}
		btn.classList.toggle('obsidium-snap-hover', Boolean(hovered));
		btn.classList.toggle('obsidium-snap-active', Boolean(pressed));
	};

	const isButtonUnobstructed = (btn, rect) => {
		if (!btn || !btn.isConnected) {
			return false;
		}
		if (document.getElementById('obsidium-splash')) {
			return false;
		}
		if (document.querySelector('.monaco-workbench.fullscreen')) {
			return false;
		}
		if (rect.width <= 0 || rect.height <= 0) {
			return false;
		}
		const cs = getComputedStyle(btn);
		if (cs.display === 'none' || cs.visibility === 'hidden' || Number(cs.opacity) === 0) {
			return false;
		}
		// Si un dialogo modal o menu cubre el boton, ocultamos el overlay para no robar clics.
		const cx = rect.left + rect.width / 2;
		const cy = rect.top + rect.height / 2;
		if (cx < 0 || cy < 0 || cx >= window.innerWidth || cy >= window.innerHeight) {
			return false;
		}
		const hit = document.elementFromPoint(cx, cy);
		return Boolean(hit && (hit === btn || btn.contains(hit)));
	};

	const sendRectNow = () => {
		rafId = 0;
		const btn = (currentButton && currentButton.isConnected)
			? currentButton
			: document.querySelector(BUTTON_SELECTOR);
		if (btn !== currentButton) {
			attachResizeObserver(btn);
		}

		let payload = {
			left: 0,
			top: 0,
			right: 0,
			bottom: 0,
			viewportWidth: window.innerWidth || 0,
			viewportHeight: window.innerHeight || 0,
			visible: false,
		};

		if (btn) {
			const r = btn.getBoundingClientRect();
			if (isButtonUnobstructed(btn, r)) {
				payload = {
					left: r.left,
					top: r.top,
					right: r.right,
					bottom: r.bottom,
					viewportWidth: window.innerWidth || 0,
					viewportHeight: window.innerHeight || 0,
					visible: true,
				};
			}
		}

		const key = payload.visible
			? `${payload.left.toFixed(2)},${payload.top.toFixed(2)},${payload.right.toFixed(2)},${payload.bottom.toFixed(2)},${payload.viewportWidth},${payload.viewportHeight}`
			: 'hidden';
		if (key === lastPayloadKey) {
			return;
		}
		lastPayloadKey = key;

		window.__TAURI_INTERNALS__
			?.invoke('plugin:workbench|update_maximize_rect', { rect: payload })
			.catch(() => {});
	};

	const scheduleSync = () => {
		if (!rafId) {
			rafId = requestAnimationFrame(sendRectNow);
		}
	};

	const attachResizeObserver = (btn) => {
		if (resizeObserver) {
			resizeObserver.disconnect();
			resizeObserver = null;
		}
		currentButton = btn || null;
		if (typeof ResizeObserver === 'function') {
			resizeObserver = new ResizeObserver(scheduleSync);
			if (document.documentElement) {
				resizeObserver.observe(document.documentElement);
			}
			if (currentButton) {
				resizeObserver.observe(currentButton);
			}
		}
	};

	// Solo la barra de titulo, el tema/pantalla completa y los dialogos que se cuelgan de la raiz:
	// vigilar todo el documento recalcularia el diseno con cada letra que se escribe.
	let watched = null;
	const domObserver = new MutationObserver(scheduleSync);
	const watchWorkbench = () => {
		const workbench = document.querySelector('.monaco-workbench');
		const titlebar = workbench?.querySelector('.part.titlebar');
		if (!titlebar) {
			return false;
		}
		if (watched !== titlebar) {
			watched = titlebar;
			domObserver.disconnect();
			domObserver.observe(document.body, { childList: true });
			domObserver.observe(workbench, { childList: true, attributes: true, attributeFilter: ['class'] });
			domObserver.observe(titlebar, { childList: true, subtree: true, attributes: true, attributeFilter: ['class', 'style'] });
			scheduleSync();
		}
		return true;
	};
	const waiting = setInterval(() => {
		if (watchWorkbench()) {
			clearInterval(waiting);
		}
	}, 250);

	addEventListener('resize', scheduleSync);
	addEventListener('focus', scheduleSync);
	if (window.visualViewport) {
		window.visualViewport.addEventListener('resize', scheduleSync);
	}
	document.addEventListener('DOMContentLoaded', () => {
		ensureStyle();
		scheduleSync();
	}, { once: true });

	scheduleSync();
})();
