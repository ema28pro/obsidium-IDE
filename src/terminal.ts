// ---------------------------------------------------------------------------
// Terminal integrada: xterm.js ↔ PTY real (portable-pty en Rust).
// Una única sesión global que vive en el panel inferior.
// ---------------------------------------------------------------------------

import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "@xterm/xterm/css/xterm.css";

let term: Terminal | null = null;
let fitAddon: FitAddon | null = null;
let sessionId: string | null = null;
let created = false;
let outputBound = false;

/** Crea (o re-adjunta) la sesión de terminal en `container`. */
export function createTerminalShell(container: HTMLElement): void {
  if (!term) {
    term = new Terminal({
      fontSize: 13,
      fontFamily: "Consolas, 'Cascadia Code', monospace",
      cursorBlink: true,
      theme: {
        background: "#1e1e1e",
        foreground: "#cccccc",
        cursor: "#aeafad",
        selectionBackground: "#264f78",
      },
    });
    fitAddon = new FitAddon();
    term.loadAddon(fitAddon);
    sessionId ??= crypto.randomUUID().slice(0, 8);

    term.onData((data) => {
      if (sessionId) void invoke("terminal_write", { id: sessionId, data });
    });
    term.onResize(({ cols, rows }) => {
      if (sessionId) void invoke("terminal_resize", { id: sessionId, cols, rows });
    });

    if (!outputBound) {
      outputBound = true;
      void listen<{ id: string; data: string }>("terminal-output", (ev) => {
        if (ev.payload.id === sessionId) term?.write(ev.payload.data);
      });
      void listen<{ id: string }>("terminal-exit", (ev) => {
        if (ev.payload.id === sessionId) {
          term?.write("\r\n\x1b[90m[proceso terminado]\x1b[0m\r\n");
          created = false;
          sessionId = crypto.randomUUID().slice(0, 8);
        }
      });
    }
  }

  if (term.element) {
    container.appendChild(term.element);
  } else {
    term.open(container);
  }

  // Ajusta al tamaño del contenedor una vez insertado en el DOM.
  requestAnimationFrame(() => fitAddon?.fit());

  if (!created) {
    created = true;
    void invoke("terminal_create", { id: sessionId, cwd: null });
  }
}
