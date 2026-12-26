// La ventana no tiene barra de Windows: el workbench dibuja la suya como en una PWA con
// `windowControlsOverlay`, y aqui se ponen los botones y el arrastre nativo.
(() => {
	// WebView2 tambien lo ejecuta dentro de los iframes: los paneles de extensiones no son la ventana.
	if (window !== window.top) {
		return;
	}
	const BUTTONS = 138, HEIGHT = 35;
	const DRAG_THRESHOLD = 4;
	const currentZoom = () => {
		const raw = Number(getComputedStyle(document.documentElement).getPropertyValue('--obsidium-zoom-factor'));
		return Number.isFinite(raw) && raw > 0 ? raw : 1;
	};
	const overlay = Object.assign(new EventTarget(), {
		visible: true,
		getTitlebarAreaRect: () => {
			const z = currentZoom();
			const w = z >= 1 ? BUTTONS / z : BUTTONS;
			return new DOMRect(0, 0, Math.max(0, innerWidth - w), HEIGHT);
		},
	});
	Object.defineProperty(navigator, 'windowControlsOverlay', { value: overlay });
	const call = (command, args = {}) => window.__TAURI_INTERNALS__.invoke(`plugin:window|${command}`, args);

	// File > New Window y Open Folder in New Window llaman a window.open con el mismo origen:
	// abrimos otra ventana Tauri real y devolvemos un stub truthy para evitar el aviso de popup bloqueado.
	const nativeOpen = window.open.bind(window);
	window.open = (rawUrl, target, features) => {
		if (typeof rawUrl === 'string' && rawUrl.length > 0) {
			try {
				const parsed = new URL(rawUrl, location.href);
				if (parsed.origin === location.origin && parsed.pathname === '/') {
					window.__TAURI_INTERNALS__
						.invoke('plugin:workbench|open_window', { url: parsed.href })
						.catch(() => {});
					return { closed: false, focus() {}, close() {} };
				}
			} catch {}
		}
		return nativeOpen(rawUrl, target, features);
	};

	if (typeof window.__OBSIDIUM_INITIAL_ZOOM__ === 'number' && Number.isFinite(window.__OBSIDIUM_INITIAL_ZOOM__)) {
		const factor = Math.pow(1.2, Math.max(-8, Math.min(8, Math.round(window.__OBSIDIUM_INITIAL_ZOOM__))));
		document.documentElement?.style.setProperty('--obsidium-zoom-factor', String(factor));
	}

	// Pantalla de arranque ligera y sin destello blanco (ciclo inspirado en Veyra Studio y DSCode).
	const themeBg = typeof window.__OBSIDIUM_THEME_BG__ === 'string' && /^#[0-9a-f]{6}$/i.test(window.__OBSIDIUM_THEME_BG__)
		? window.__OBSIDIUM_THEME_BG__
		: '#1f1f1f';
	const iconUrl = typeof window.__OBSIDIUM_ICON_URL__ === 'string' ? window.__OBSIDIUM_ICON_URL__ : '';

	const isLightHex = (hex) => {
		const n = parseInt(hex.slice(1), 16);
		const r = (n >> 16) & 255, g = (n >> 8) & 255, b = n & 255;
		return (0.299 * r + 0.587 * g + 0.114 * b) > 140;
	};

	let startupPhase = 'Booting'; // Booting -> Ready | Error
	let splashEl = null;
	let splashTimer = null;
	let splashLogo = null;

	// Solo `opacity` y `transform`: las mueve el compositor, asi no dan tirones mientras carga el editor.
	const calm = matchMedia('(prefers-reduced-motion: reduce)').matches;
	const animateLogoIn = () => {
		if (calm || !splashLogo) {
			return;
		}
		splashLogo.animate(
			[{ opacity: 0, transform: 'scale(0.9)' }, { opacity: 1, transform: 'scale(1)' }],
			{ duration: 380, easing: 'cubic-bezier(0.2, 0.8, 0.2, 1)', fill: 'backwards' }
		);
		splashLogo.animate(
			[{ transform: 'scale(1)', opacity: 1 }, { transform: 'scale(0.96)', opacity: 0.6 }],
			{ delay: 700, duration: 1000, easing: 'ease-in-out', direction: 'alternate', iterations: Infinity }
		);
	};

	// El editor ya se puede usar: la pantalla deja pasar los clics desde el primer momento del fundido.
	const fadeOutSplash = () => {
		const el = splashEl;
		splashEl = null;
		if (!el) {
			return;
		}
		el.removeAttribute('id');
		el.style.pointerEvents = 'none';
		if (!calm) {
			splashLogo?.animate([{ opacity: 0, transform: 'scale(1.15)' }], { duration: 220, easing: 'ease-out', fill: 'forwards' });
		}
		const logo = splashLogo;
		splashLogo = null;
		const remove = () => {
			logo?.getAnimations().forEach(animation => animation.cancel()); // El latido no acaba nunca.
			el.remove();
		};
		el.animate([{ opacity: 0 }], { duration: calm ? 120 : 320, easing: 'ease-out', fill: 'forwards' }).finished.then(remove, remove);
		setTimeout(remove, 1000);
	};

	const mountSplash = () => {
		if (startupPhase !== 'Booting' || splashEl) {
			return;
		}
		const root = document.documentElement;
		if (!root) {
			return;
		}
		root.style.backgroundColor = themeBg;
		const host = document.body || root;
		splashEl = document.createElement('div');
		splashEl.id = 'obsidium-splash';
		splashEl.style.cssText = `position:fixed;inset:0;z-index:2147483647;display:flex;flex-direction:column;align-items:center;justify-content:center;gap:16px;background:${themeBg};user-select:none;`;
		if (iconUrl) {
			const img = document.createElement('img');
			img.src = iconUrl;
			img.width = 72;
			img.height = 72;
			img.alt = '';
			img.draggable = false;
			img.style.cssText = 'width:72px;height:72px;object-fit:contain;';
			splashEl.appendChild(img);
			splashLogo = img;
		}
		host.appendChild(splashEl);
		animateLogoIn();
		splashTimer = setTimeout(() => {
			if (startupPhase !== 'Booting' || !splashEl) {
				return;
			}
			startupPhase = 'Error';
			splashLogo?.getAnimations().forEach((animation) => animation.cancel());
			const fg = isLightHex(themeBg) ? '#1f1f1f' : '#e4e4e4';
			const btnBg = isLightHex(themeBg) ? '#e5e5e5' : '#2f2f2f';
			const btnBorder = isLightHex(themeBg) ? '#c4c4c4' : '#4a4a4a';
			const msg = document.createElement('div');
			msg.textContent = 'No se pudo cargar el editor en 30 s.';
			msg.style.cssText = `font:14px/1.4 "Segoe UI",system-ui,sans-serif;color:${fg};`;
			const retry = document.createElement('button');
			retry.type = 'button';
			retry.textContent = 'Reintentar';
			retry.style.cssText = `padding:6px 16px;border-radius:4px;border:1px solid ${btnBorder};background:${btnBg};color:${fg};font:13px "Segoe UI",system-ui,sans-serif;cursor:pointer;`;
			retry.addEventListener('click', () => location.reload());
			splashEl.append(msg, retry);
		}, 30000);
	};

	const dismissSplashIfPainted = () => {
		if (startupPhase === 'Ready') {
			return true;
		}
		const wb = document.querySelector('.monaco-workbench');
		if (!wb) {
			return false;
		}
		const ready = wb.querySelector('.part.statusbar .statusbar-item')
			|| wb.querySelector('.part.editor');
		if (!ready || wb.getBoundingClientRect().height <= 0) {
			return false;
		}
		startupPhase = 'Ready';
		if (splashTimer) {
			clearTimeout(splashTimer);
			splashTimer = null;
		}
		requestAnimationFrame(() => requestAnimationFrame(fadeOutSplash));
		return true;
	};

	let lastSavedThemeBg = themeBg.toLowerCase();
	const rgbToHex = (color) => {
		const m = color && color.match(/rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)/);
		if (!m) {
			return null;
		}
		const h = (v) => Math.max(0, Math.min(255, Number(v))).toString(16).padStart(2, '0');
		return `#${h(m[1])}${h(m[2])}${h(m[3])}`;
	};

	const syncThemeBackground = () => {
		const wb = document.querySelector('.monaco-workbench');
		if (!wb) {
			return;
		}
		const style = getComputedStyle(wb);
		const raw = style.getPropertyValue('--vscode-editor-background').trim() || style.backgroundColor;
		let hex = /^#[0-9a-f]{6}$/i.test(raw) ? raw.toLowerCase() : rgbToHex(raw);
		if (!hex) {
			hex = rgbToHex(style.backgroundColor);
		}
		if (hex && hex !== lastSavedThemeBg) {
			lastSavedThemeBg = hex;
			document.documentElement.style.backgroundColor = hex;
			window.__TAURI_INTERNALS__
				.invoke('plugin:workbench|save_theme', { bg: hex })
				.catch(() => {});
		}
	};

	mountSplash();
	document.addEventListener('DOMContentLoaded', mountSplash, { once: true });

	const addStyle = (css) => {
		const attach = () => {
			const host = document.head || document.documentElement;
			if (!host) {
				return false;
			}
			const style = document.createElement('style');
			style.textContent = css;
			host.appendChild(style);
			return true;
		};
		if (!attach()) {
			document.addEventListener('DOMContentLoaded', attach, { once: true });
		}
	};

	// wry activa IsNonClientRegionSupportEnabled(true), pero WebView2 vive en un HWND hijo
	// (WRY_WEBVIEW): -webkit-app-region: drag hace maximizar con doble clic pero bloquea el arrastre.
	// Desactivarlo aqui (patron de SideX titlebarPart.ts) deja que nuestro mousedown/dblclick mande.
	// Tambien compensa el zoom en los botones de ventana (como titlebarpart.css en escritorio).
	addStyle(`
		.monaco-workbench .part.titlebar > .titlebar-container > .titlebar-drag-region {
			-webkit-app-region: no-drag !important;
			app-region: no-drag !important;
			cursor: default;
		}
		.monaco-workbench.web .part.titlebar .titlebar-right .window-controls-container {
			width: calc(${BUTTONS}px / var(--zoom-factor, var(--obsidium-zoom-factor, 1))) !important;
		}
		.monaco-workbench.web .part.titlebar .titlebar-container.counter-zoom .titlebar-right .window-controls-container {
			width: ${BUTTONS}px !important;
		}
		.monaco-workbench.web .part.titlebar .titlebar-container:not(.counter-zoom) .titlebar-right .window-controls-container > .window-icon {
			zoom: calc(1 / var(--zoom-factor, var(--obsidium-zoom-factor, 1)));
			flex-shrink: 0;
		}
	`);

	// Solo cuando Windows usa su fallback I-beam claro (sin contorno oscuro) y en temas claros:
	// sustituye por un I-beam oscuro con borde claro; reacciona en vivo al cambiar de tema.
	if (window.__OBSIDIUM_LIGHT_IBEAM_FIX__ === true) {
		const ibeamSvg = encodeURIComponent(
			'<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 20 20">' +
			'<path d="M6 2h8v2h-3v12h3v2H6v-2h3V4H6z" fill="#111111" stroke="#ffffff" stroke-width="1.4" stroke-linejoin="round" paint-order="stroke"/>' +
			'</svg>'
		);
		const cursorRule = `cursor: url("data:image/svg+xml,${ibeamSvg}") 10 10, text !important;`;
		const lightRoots = ['.monaco-workbench.vs', '.monaco-workbench.hc-light'];
		const textTargets = [
			'.monaco-editor .view-lines',
			'.monaco-editor .lines-content',
			'.monaco-editor .inputarea',
			'.monaco-editor.mouse-target',
			'input[type="text"]',
			'input[type="search"]',
			'input[type="url"]',
			'input[type="email"]',
			'input[type="password"]',
			'input:not([type])',
			'textarea',
			'[contenteditable="true"]',
			'.xterm-screen',
			'.xterm-rows',
			'.xterm-helper-textarea',
		];
		const selectors = lightRoots.flatMap((root) => textTargets.map((t) => `${root} ${t}`)).join(',\n');
		addStyle(`${selectors} {\n\t${cursorRule}\n}`);
	}

	// Adaptado de SideX (MIT) src/main.ts: setupNativeWindowDragging y TITLEBAR_NO_DRAG_SELECTOR.
	const NO_DRAG_SELECTOR = [
		'a[href]', 'button', 'input', 'select', 'textarea',
		'[contenteditable="true"]', '[draggable="true"]',
		'[role="button"]', '[role="menuitem"]',
		'.action-item', '.command-center', '.window-controls-container', '.window-icon',
		'.menubar', '.monaco-menu', '.monaco-menu-container', '.context-view',
		'.monaco-action-bar', '.action-toolbar-container',
		'.center-adjacent-toolbar-container', '.update-toolbar-container',
	].join(', ');

	const isDraggableTarget = (target) => {
		const el = target instanceof Element ? target : null;
		return Boolean(el && el.closest('.part.titlebar') && !el.closest(NO_DRAG_SELECTOR));
	};

	let dragOrigin = null;
	const clearDrag = () => { dragOrigin = null; };

	document.addEventListener('mousedown', (e) => {
		if (e.button !== 0 || e.defaultPrevented || !isDraggableTarget(e.target)) {
			return;
		}
		if (e.detail === 2) {
			clearDrag();
			e.preventDefault();
			call('toggle_maximize').catch(() => {});
			return;
		}
		if (e.detail === 1) {
			e.preventDefault();
			dragOrigin = { x: e.screenX, y: e.screenY };
		}
	});

	addEventListener('mousemove', (e) => {
		if (!dragOrigin) {
			return;
		}
		if ((e.buttons & 1) === 0) {
			clearDrag();
			return;
		}
		if (Math.hypot(e.screenX - dragOrigin.x, e.screenY - dragOrigin.y) >= DRAG_THRESHOLD) {
			clearDrag();
			call('start_dragging').catch(() => {});
		}
	});

	addEventListener('mouseup', clearDrag);
	addEventListener('blur', clearDrag);

	document.addEventListener('dragstart', (e) => {
		const el = e.target instanceof Element ? e.target : null;
		if (el?.closest('.part.titlebar') && !el.closest('[draggable="true"]')) {
			e.preventDefault();
		}
	});

	let controlsReady = false;
	let themeObserver = null;
	const observer = new MutationObserver(() => {
		mountSplash();
		const painted = dismissSplashIfPainted();
		if (painted && !themeObserver) {
			syncThemeBackground();
			const wb = document.querySelector('.monaco-workbench');
			if (wb) {
				themeObserver = new MutationObserver(syncThemeBackground);
				themeObserver.observe(wb, { attributes: true, attributeFilter: ['class', 'style'] });
			}
		}
		if (controlsReady) {
			if (painted) {
				observer.disconnect();
			}
			return;
		}
		const container = document.querySelector('.part.titlebar .titlebar-right .window-controls-container');
		if (!container) {
			return;
		}
		controlsReady = true;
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
