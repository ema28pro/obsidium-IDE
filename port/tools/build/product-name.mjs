// Menciones al producto en los textos. Se respetan los nombres propios de Microsoft y los temas.
// `\n` sin procesar (los package.nls.json se leen como texto) no cuenta como separador de palabra.
export const VSCODE_NAME = /(?:\b|(?<=\\n))(?:Visual Studio Code|VS Code)\b(?! (?:Marketplace|for Education|Dark|Light|Insiders))/g;
