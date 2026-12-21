import fs from "node:fs";
let h = fs.readFileSync("index.html", "utf8");
// Pestaña Bienvenido (como el tab "Bienvenido" de VSCode): vive en editor-host,
// con Inicio, Recientes y botón Abrir carpeta — estilo Antigravity/VSCode.
const tabHtml = `
          <div id="welcome-tab" class="hidden">
            <div class="wt-inner">
              <div class="wt-logo">O</div>
              <h1>Obsidium</h1>
              <div class="wt-actions">
                <button id="wt-open-folder" class="wt-primary">📂 &nbsp;Abrir carpeta…</button>
                <button id="wt-open-notes">📌 &nbsp;Abrir vault de notas</button>
              </div>
              <div class="wt-section">Recientes</div>
              <div id="wt-recents" class="wt-recents"></div>
              <div class="wt-section">Inicio</div>
              <div class="wt-links">
                <button class="wt-link" id="wt-new-note">📄 Nueva nota…</button>
                <button class="wt-link" id="wt-graph">🕸 Grafo del vault</button>
                <button class="wt-link" id="wt-ext-install">🧩 Instalar extensión (.vsix)…</button>
              </div>
              <p class="wt-hint">Los archivos <code>.md</code> obtienen vista previa (Ctrl+E) y grafo.</p>
            </div>
          </div>
          <div id="editor-host"></div>
`;
h = h.replace("          <div id=\"editor-host\"></div>", tabHtml);
fs.writeFileSync("index.html", h);
console.log("pestaña Bienvenido insertada");
