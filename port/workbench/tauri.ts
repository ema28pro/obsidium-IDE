// El puente con la parte nativa. No existe en las pruebas, que abren el workbench en un navegador.

export type TauriInternals = {
	invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T>;
};

export function tauriInternals(): TauriInternals | undefined {
	return (window as unknown as { __TAURI_INTERNALS__?: TauriInternals }).__TAURI_INTERNALS__;
}
