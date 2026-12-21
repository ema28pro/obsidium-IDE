// Fixture de prueba del extension host de Obsidium: views + viewsContainers.
// Ejercita: createTreeView (TreeItem + CollapsibleState + command),
// onDidChangeTreeData (EventEmitter.fire → tree_changed), y
// registerWebviewViewProvider (html + postMessage + onDidReceiveMessage).
// Flujo de prueba manual: node host.mjs + JSON por stdin (ver reporte abajo).
const vscode = require("vscode");

function activate(context) {
  // 1) Tree view: 3 items raíz; "Raíz A" es expandible (2 hijos), "Raíz B"
  //    tiene un comando y "Raíz C" es plana.
  const onDidChangeTreeData = new vscode.EventEmitter();
  class TestTreeProvider {
    getChildren(element) {
      if (!element) {
        const a = new vscode.TreeItem("Raíz A", vscode.TreeItemCollapsibleState.Collapsed);
        const b = new vscode.TreeItem("Raíz B (comando)", vscode.TreeItemCollapsibleState.None);
        b.command = { command: "testViews.ping", title: "Ping", arguments: ["desde Raíz B"] };
        const c = new vscode.TreeItem("Raíz C");
        return [a, b, c];
      }
      // Hijos del elemento expandido (llega serializado: usamos el label).
      const kids = [
        new vscode.TreeItem(`${element.label} · hijo 1`),
        new vscode.TreeItem(`${element.label} · hijo 2`),
      ];
      kids[0].command = { command: "testViews.ping", title: "Ping", arguments: [element.label] };
      return kids;
    }
    getTreeItem(item) {
      return item;
    }
  }
  const provider = new TestTreeProvider();
  provider.onDidChangeTreeData = onDidChangeTreeData.event;
  context.subscriptions.push(vscode.window.createTreeView("testTree", { treeDataProvider: provider }));

  context.subscriptions.push(
    vscode.commands.registerCommand("testViews.ping", (label) => {
      onDidChangeTreeData.fire(); // debe producir un tree_changed { viewId }
      return `ping ${label}`;
    })
  );

  // 2) Webview view con un botón: al pulsarlo manda un mensaje al host
  //    (marcado por el frontend con { __obsidiumExt, viewId, msg }) y muestra
  //    el eco que devuelve la extensión vía webview.postMessage.
  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider("testWebview", {
      resolveWebviewView(view) {
        view.webview.html = `<!doctype html><html><body style="font-family:sans-serif">
          <button id="b">Enviar mensaje</button>
          <div id="out">sin mensajes</div>
          <script>
            document.getElementById("b").addEventListener("click", function () {
              window.parent.postMessage(
                { __obsidiumExt: true, viewId: "testWebview", msg: { cmd: "hola", n: 1 } },
                "*"
              );
              document.getElementById("out").textContent = "enviado";
            });
            window.addEventListener("message", function (e) {
              if (e.data && e.data.extFromHost !== undefined) {
                document.getElementById("out").textContent = "eco: " + JSON.stringify(e.data.extFromHost);
              }
            });
          <\/script></body></html>`;
        view.webview.onDidReceiveMessage((msg) => {
          // Eco: la extensión responde al webview (debe salir como
          // webview_message { viewId, msg } y el frontend lo reenvía al iframe).
          view.webview.postMessage({ extEcho: msg, recibidoEn: new Date().toISOString() });
          return Promise.resolve(true);
        });
      },
    })
  );

  context.subscriptions.push(
    vscode.commands.registerCommand("testViews.status", () => "fixture de vistas activa")
  );
}

function deactivate() {}

module.exports = { activate, deactivate };
