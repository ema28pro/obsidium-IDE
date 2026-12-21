// Fixture de prueba del extension host de Obsidium (NO es una extensión real
// para usuarios). Ejercita: formateo, completado, showQuickPick, showMessage
// con items, showInputBox y la notificación de tema. Flujo de prueba manual en
// src-tauri/EXT-API-NOTES.md.
const vscode = require("vscode");

function activate(context) {
  const out = vscode.window.createOutputChannel("TestExt");

  // 1) Formateador: prefija el documento completo con "// formateado\n".
  //    Ejercita Range + TextEdit (constructor y getText del documento falso).
  const formatter = {
    provideDocumentFormattingEdits(document) {
      const lastLine = document.lineAt(document.lineCount - 1);
      const fullRange = new vscode.Range(0, 0, document.lineCount - 1, lastLine.text.length);
      return [new vscode.TextEdit(fullRange, "// formateado\n" + document.getText())];
    },
  };
  context.subscriptions.push(
    vscode.languages.registerDocumentFormattingEditProvider("javascript", formatter)
  );

  // 2) Proveedor de completado (comprueba que el flujo existente sigue vivo).
  context.subscriptions.push(
    vscode.languages.registerCompletionItemProvider("javascript", {
      provideCompletionItems(document, position) {
        const word = document.getWordUntilPosition(position);
        return [
          { label: "testItem", kind: vscode.CompletionItemKind?.Function ?? 3, detail: "fixture" },
          { label: word.word + "Sufijo", kind: 2 },
        ];
      },
    })
  );

  // 3) showQuickPick al activarse (fire-and-forget para no bloquear el load).
  //    El host notifica window_quickpick { id: "ui1", ... } y queda pendiente
  //    hasta que llegue resolveQuickPick { id: "ui1", picked }.
  vscode.window.showQuickPick(["A", "B"], { placeHolder: "Elige una letra" }).then((r) => {
    out.appendLine(`quickpick elegido: ${JSON.stringify(r) ?? "undefined"}`);
  });

  // 4) showMessage con items → window_message { id: "uiN", items } + resolveMessage.
  context.subscriptions.push(
    vscode.commands.registerCommand("testExt.showMessage", async () => {
      const r = await vscode.window.showInformationMessage("¿Continuar?", ["Sí", "No"]);
      out.appendLine(`mensaje elegido: ${JSON.stringify(r) ?? "undefined"}`);
      return r;
    })
  );

  // 5) showInputBox → window_inputbox { id } + resolveInputBox { id, value }.
  context.subscriptions.push(
    vscode.commands.registerCommand("testExt.showInputBox", async () => {
      const r = await vscode.window.showInputBox({ placeHolder: "Escribe algo" });
      out.appendLine(`inputbox recibido: ${JSON.stringify(r) ?? "undefined"}`);
      return r;
    })
  );

  // 6) window.activeTextEditor (documento falso del último openText).
  out.appendLine(
    `activeTextEditor: ${vscode.window.activeTextEditor?.document?.uri?.fsPath ?? "null"}`
  );

  // Comando para re-verificar activeTextEditor tras un openText/changeText.
  context.subscriptions.push(
    vscode.commands.registerCommand("testExt.activeEditor", () => {
      const editor = vscode.window.activeTextEditor;
      const info = {
        path: editor?.document?.uri?.fsPath ?? null,
        languageId: editor?.document?.languageId ?? null,
        lineCount: editor?.document?.lineCount ?? null,
        firstLine: editor?.document?.lineAt?.(0)?.text ?? null,
      };
      out.appendLine(`activeTextEditor ahora: ${JSON.stringify(info)}`);
      return info;
    })
  );

  // 7) Comando que ejercita los no-ops documentados (findFiles/openTextDocument):
  //    deben emitir un warning claro y resolver undefined (no romper).
  context.subscriptions.push(
    vscode.commands.registerCommand("testExt.noops", async () => {
      const files = await vscode.workspace.findFiles("**/*.js");
      const doc = await vscode.workspace.openTextDocument("C:/noexiste.js").catch((e) => `rechazada: ${e.message}`);
      out.appendLine(`findFiles → ${JSON.stringify(files)} / openTextDocument → ${JSON.stringify(doc)}`);
      return { files, doc };
    })
  );

  out.appendLine("test-ext activada");
}

function deactivate() {}

module.exports = { activate, deactivate };
