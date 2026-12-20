import { defineConfig } from "vite";

// Evitamos que Vite limpie la consola y configuramos el puerto fijo
// que espera Tauri en `devUrl`.
export default defineConfig({
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
  },
  envPrefix: ["VITE_", "TAURI_"],
  build: {
    target: "chrome105",
    outDir: "dist",
  },
});
