# Lecciones de otros editores

Fallos reales de proyectos parecidos y qué hacemos para no repetirlos. El
21-12-2026 se descargaron 2042 issues y pull requests; se repasaron los títulos de
los que podían afectarnos y se leyeron a fondo los más graves. De RSCode son los
1.000 más recientes; de Zed, Tauri, wry y WebView2, una selección por búsqueda.

✅ comprobado · 🟡 a medias · ⬜ falta probar · ➖ no nos afecta por diseño

**64 riesgos, 152 casos:** ✅ 19 · 🟡 12 · ⬜ 30 · ➖ 3

## Extensiones

| | Fallo | Dónde | En Obsidium |
|---|---|---|---|
| ✅ | Claude Code u otras extensiones no se instalan | SideX [#121](https://github.com/Sidenai/sidex/issues/121), SideX [#136](https://github.com/Sidenai/sidex/issues/136), SideX [#55](https://github.com/Sidenai/sidex/issues/55) | Interfaz (`claude-panel`, `gitlens`, `eslint`…): once extensiones reales de Open VSX se instalan y funcionan en Node y en Bun |
| ✅ | Desinstalar da error o no hace nada | SideX [#58](https://github.com/Sidenai/sidex/issues/58), SideX [#16](https://github.com/Sidenai/sidex/issues/16), SideX [#98](https://github.com/Sidenai/sidex/issues/98), Zed [#18153](https://github.com/zed-industries/zed/issues/18153) | Headless (`extension-uninstall`): sale de la lista tras recargar; la carpeta en disco solo se informa, no se comprueba |
| 🟡 | Al desinstalar, la carpeta nunca se borra y ocupa disco | RSCode [#734](https://github.com/rokartur/rscode/issues/734) | Usamos el nombre real de la carpeta, con prueba; falta verlo tras reiniciar |
| 🟡 | Se instala la versión de otro sistema | SideX [#122](https://github.com/Sidenai/sidex/issues/122), SideX [#105](https://github.com/Sidenai/sidex/issues/105) | Elegimos la plataforma, con prueba; falta una extensión nativa real |
| 🟡 | Extensiones que usan el `node-pty` del editor no arrancan (Gemini) | RSCode [#1335](https://github.com/rokartur/rscode/issues/1335), RSCode [#1256](https://github.com/rokartur/rscode/issues/1256) | Interfaz (`gemini-panel`): el panel se dibuja y pide la cuenta; falta usarlo con sesión |
| ✅ | El panel de Antigravity o Codex queda en blanco | RSCode [#1432](https://github.com/rokartur/rscode/issues/1432), RSCode [#626](https://github.com/rokartur/rscode/issues/626), RSCode [#572](https://github.com/rokartur/rscode/issues/572) | Interfaz (`codex-panel`, `claude-panel`, `gemini-panel`): se dibujan con Node y con Bun |
| ⬜ | Chats que cargan código por partes se quedan esperando por CORS | RSCode [#1468](https://github.com/rokartur/rscode/issues/1468) | Probar una extensión con módulos cargados en diferido |
| ⬜ | Con unas 60 extensiones, el proceso Bun usa 1 GB y todo se congela | RSCode [#971](https://github.com/rokartur/rscode/issues/971) | Prueba de carga con muchas extensiones |
| 🟡 | Bun no arranca en procesadores antiguos | RSCode [#1086](https://github.com/rokartur/rscode/issues/1086) | Se prueba antes de usarlo: si no arranca, se pasa a Node |
| ✅ | Iconos de extensiones y temas de iconos vacíos | SideX [#119](https://github.com/Sidenai/sidex/issues/119), RSCode [#859](https://github.com/rokartur/rscode/issues/859), RSCode [#620](https://github.com/rokartur/rscode/issues/620), RSCode [#1237](https://github.com/rokartur/rscode/issues/1237), RSCode [#1503](https://github.com/rokartur/rscode/issues/1503) | Interfaz (`material-icons`): el explorador pinta los iconos |
| 🟡 | Botones de extensiones que no se ven o cuyo comando no existe | SideX [#95](https://github.com/Sidenai/sidex/issues/95), SideX [#96](https://github.com/Sidenai/sidex/issues/96), SideX [#83](https://github.com/Sidenai/sidex/issues/83) | Interfaz (`gitlens`): autor en la barra, márgenes, comparar e historial; falta probar más extensiones |
| 🟡 | Python: Pylance no arranca o el intérprete no cambia | RSCode [#1178](https://github.com/rokartur/rscode/issues/1178), RSCode [#1198](https://github.com/rokartur/rscode/issues/1198) | Interfaz (`python`): encuentra el intérprete. Pylance no está en Open VSX |
| ⬜ | Depurar C++ falla | RSCode [#1280](https://github.com/rokartur/rscode/issues/1280) | Probar el depurador |
| ⬜ | Extensiones muy grandes (439 MB) | RSCode [#1345](https://github.com/rokartur/rscode/issues/1345) | El límite es de 2 GB; probar una grande |
| ✅ | Una carpeta sin confianza ejecuta extensiones bloqueadas | RSCode [#1347](https://github.com/rokartur/rscode/issues/1347), RSCode [#1367](https://github.com/rokartur/rscode/issues/1367), RSCode [#1304](https://github.com/rokartur/rscode/issues/1304) | Interfaz (`untrusted-folder`): no se ejecutan hasta confiar en la carpeta |
| ➖ | Reescribir el extension host rompe extensiones una a una | SideX [#54](https://github.com/Sidenai/sidex/issues/54), RSCode [#629](https://github.com/rokartur/rscode/issues/629), RSCode [#816](https://github.com/rokartur/rscode/issues/816) | Usamos el original de VS Code |

## Paneles web (chats de IA)

| | Fallo | Dónde | En Obsidium |
|---|---|---|---|
| 🟡 | Pegar con Ctrl+V no hace nada | RSCode [#760](https://github.com/rokartur/rscode/issues/760), RSCode [#1296](https://github.com/rokartur/rscode/issues/1296), RSCode [#895](https://github.com/rokartur/rscode/issues/895) | Portapapeles comprobado a mano; falta pegar en el chat de Claude Code |
| ⬜ | Pegar capturas de pantalla | RSCode [#1019](https://github.com/rokartur/rscode/issues/1019), Zed [#58363](https://github.com/zed-industries/zed/issues/58363), Terax [#192](https://github.com/crynta/terax-ai/issues/192) | Probar en chat y terminal |
| ⬜ | Lo que escribes va al panel que tenía el foco antes | RSCode [#864](https://github.com/rokartur/rscode/issues/864) | Probar cambiando entre editor y chat |
| ➖ | El panel tapa notificaciones y menús | RSCode [#1447](https://github.com/rokartur/rscode/issues/1447), RSCode [#1489](https://github.com/rokartur/rscode/issues/1489), RSCode [#1339](https://github.com/rokartur/rscode/issues/1339) | Los nuestros van dentro de la página, no en ventanas aparte |
| ✅ | La vista previa de Markdown no abre o se cuelga | RSCode [#1188](https://github.com/rokartur/rscode/issues/1188), SideX [#83](https://github.com/Sidenai/sidex/issues/83) | Headless (`markdown-preview`): abre la vista previa y el webview muestra el `h1`; no se prueba que se cuelgue con archivos grandes |

## Terminal

| | Fallo | Dónde | En Obsidium |
|---|---|---|---|
| 🟡 | AltGr no escribe `@`, `#`, `{` (teclado en español) | RSCode [#1464](https://github.com/rokartur/rscode/issues/1464), RSCode [#1460](https://github.com/rokartur/rscode/issues/1460) | Headless (`altgr-and-spanish`): eventos sintéticos AltGr y español en editor y terminal; falta el teclado real en español |
| 🟡 | Ctrl+C no copia la selección | RSCode [#1425](https://github.com/rokartur/rscode/issues/1425), RSCode [#1053](https://github.com/rokartur/rscode/issues/1053), Terax [#347](https://github.com/crynta/terax-ai/issues/347) | Portapapeles comprobado a mano; falta confirmar Ctrl+C en el terminal |
| ⬜ | Claude Code en el terminal se dibuja duplicado al cambiar el tamaño | Zed [#52184](https://github.com/zed-industries/zed/issues/52184), Zed [#40018](https://github.com/zed-industries/zed/issues/40018) | Probar |
| ✅ | Se congela con mucha salida o al mantener una tecla | RSCode [#762](https://github.com/rokartur/rscode/issues/762), Zed [#50883](https://github.com/zed-industries/zed/issues/50883), Terax [#443](https://github.com/crynta/terax-ai/issues/443) | Interfaz (`terminal-flood`): con 300.000 líneas, la peor pausa fue de 100 ms |
| ✅ | El terminal abre pero no muestra nada | SideX [#117](https://github.com/Sidenai/sidex/issues/117), Terax [#515](https://github.com/crynta/terax-ai/issues/515) | Headless (`terminal-profiles`): PowerShell, cmd y Git Bash abren y ejecutan un comando |
| ✅ | Los terminales se pierden al recargar o al ocultar el panel | RSCode [#897](https://github.com/rokartur/rscode/issues/897), Codetta [#4](https://github.com/getcodetta/codetta/issues/4), Terax [#134](https://github.com/crynta/terax-ai/issues/134) | Headless (`terminal-survives`, `terminal-reload`): el terminal sigue (mismo PID) al ocultar el panel y tras recargar, con el mismo historial |
| ⬜ | El prompt personalizado (Starship) no aparece | SideX [#112](https://github.com/Sidenai/sidex/issues/112) | Probar |
| ⬜ | Instalado con MSI, el terminal no sigue enlaces (Scoop, pnpm) | Terax [#1049](https://github.com/crynta/terax-ai/issues/1049), Tauri [#16642](https://github.com/tauri-apps/tauri/issues/16642) | Usar NSIS; probar la app recién instalada |
| ✅ | Parpadean ventanas negras de consola | RSCode [#827](https://github.com/rokartur/rscode/issues/827), RSCode [#652](https://github.com/rokartur/rscode/issues/652), RSCode [#633](https://github.com/rokartur/rscode/issues/633), RSCode [#548](https://github.com/rokartur/rscode/issues/548), Zed [#18371](https://github.com/zed-industries/zed/issues/18371), Zed [#41388](https://github.com/zed-industries/zed/issues/41388) | Revisado en el código: todas las consolas auxiliares se lanzan ocultas |

## Archivos, búsqueda y Git

| | Fallo | Dónde | En Obsidium |
|---|---|---|---|
| ✅ | La comparación de Git guarda una copia vieja y **pisa cambios hechos fuera** | RSCode [#1492](https://github.com/rokartur/rscode/issues/1492) | Headless (`diff-external-change`): el cambio externo sigue en disco tras guardar desde el diff, o aparece aviso. Prioridad alta: pierde trabajo |
| ✅ | «Guardar área de trabajo como» borra el archivo | RSCode [#1373](https://github.com/rokartur/rscode/issues/1373) | Headless (`save-workspace-as`): crea el `.code-workspace` y los archivos de la carpeta quedan intactos. Prioridad alta: pierde trabajo |
| ✅ | Preparar un segundo fragmento quita el primero | RSCode [#719](https://github.com/rokartur/rscode/issues/719) | Interfaz (`stage-two-hunks`): se preparan los dos. Los fallos anteriores eran de la prueba, cuya ventana no avisaba de que tenía el foco |
| 🟡 | Rutas con otra mayúscula de unidad o `\\?\` rompen Git y búsqueda | RSCode [#1459](https://github.com/rokartur/rscode/issues/1459), RSCode [#1457](https://github.com/rokartur/rscode/issues/1457), Zed [#18416](https://github.com/zed-industries/zed/issues/18416), Zed [#20559](https://github.com/zed-industries/zed/issues/20559) | Headless (`find-in-files`): con `C:` en la URL y `c:` al abrir, Git detecta el repo y buscar y reemplazar funciona. Falta la ruta `\\?\` |
| ✅ | Archivos UTF-8 con BOM o en otra codificación no abren | SideX [#90](https://github.com/Sidenai/sidex/issues/90), Codetta [#3](https://github.com/getcodetta/codetta/issues/3) | Headless (`encodings`): abre UTF-8 con BOM, UTF-16 LE y Windows-1252; al guardar UTF-8 conserva BOM y CRLF. Falta guardar en UTF-16 y Windows-1252 |
| ⬜ | Abrir una carpeta cierra el programa | RSCode [#555](https://github.com/rokartur/rscode/issues/555), RSCode [#636](https://github.com/rokartur/rscode/issues/636), RSCode [#637](https://github.com/rokartur/rscode/issues/637), RSCode [#756](https://github.com/rokartur/rscode/issues/756) | Abrimos por argumento; falta «Abrir carpeta» del menú |
| ⬜ | Se reabre una carpeta que ya no existe | RSCode [#1476](https://github.com/rokartur/rscode/issues/1476), RSCode [#1244](https://github.com/rokartur/rscode/issues/1244) | Probar |
| ✅ | No se pueden borrar o renombrar carpetas con contenido | Zed [#36241](https://github.com/zed-industries/zed/issues/36241) | Headless (`file-ops`): crear, renombrar y borrar archivos y carpetas con contenido en el Explorador |
| ✅ | Arrastrar archivos no funciona | SideX [#31](https://github.com/Sidenai/sidex/issues/31), RSCode [#1290](https://github.com/rokartur/rscode/issues/1290), RSCode [#1264](https://github.com/rokartur/rscode/issues/1264), Tauri [#14643](https://github.com/tauri-apps/tauri/issues/14643), wry [#1639](https://github.com/tauri-apps/wry/issues/1639) | Comprobado a mano en la ventana real |
| ⬜ | Git no detecta el repositorio o se queda buscando | RSCode [#551](https://github.com/rokartur/rscode/issues/551), RSCode [#571](https://github.com/rokartur/rscode/issues/571), RSCode [#1259](https://github.com/rokartur/rscode/issues/1259), SideX [#109](https://github.com/Sidenai/sidex/issues/109) | Detecta la rama; faltan repos múltiples y ver diferencias |
| ✅ | Los cambios de archivos hechos fuera no se ven | Terax [#407](https://github.com/crynta/terax-ai/issues/407), Terax [#209](https://github.com/crynta/terax-ai/issues/209) | Headless (`file-ops`): una carpeta con archivos anidados creada desde fuera aparece sola en el Explorador |
| ✅ | Un archivo JSON de una sola línea enorme congela el editor | RSCode [#1421](https://github.com/rokartur/rscode/issues/1421), RSCode [#1013](https://github.com/rokartur/rscode/issues/1013) | Headless (`long-line-json`): abre un JSON de una línea de 5 MB y responde en menos de 1 s |

## Ventana y Windows

| | Fallo | Dónde | En Obsidium |
|---|---|---|---|
| 🟡 | Doble barra de título | SideX [#93](https://github.com/Sidenai/sidex/issues/93), SideX [#25](https://github.com/Sidenai/sidex/issues/25), SideX [#89](https://github.com/Sidenai/sidex/issues/89) | Corrección escrita, sin comprobar |
| ⬜ | Sin barra de Windows se pierde el ajuste de ventanas de Windows 11 | Tauri [#4531](https://github.com/tauri-apps/tauri/issues/4531) | Es probable que nos pase con la barra nueva; comprobar |
| ⬜ | Sin barra de Windows, la ventana parpadea al maximizar | Tauri [#16797](https://github.com/tauri-apps/tauri/issues/16797), Tauri [#16799](https://github.com/tauri-apps/tauri/issues/16799) | Medido en Windows 10; comprobar en 11 |
| ⬜ | Los enlaces `target=_blank` no hacen nada | Tauri [#15872](https://github.com/tauri-apps/tauri/issues/15872) | Nos afecta de lleno; probar enlaces de extensiones |
| ⬜ | «Nueva ventana» no abre nada | SideX [#81](https://github.com/Sidenai/sidex/issues/81), SideX [#108](https://github.com/Sidenai/sidex/issues/108) | Probar |
| ⬜ | Bloqueo al abrir o cerrar una ventana desde otra | wry [#583](https://github.com/tauri-apps/wry/issues/583), Tauri [#16609](https://github.com/tauri-apps/tauri/issues/16609), Tauri [#16811](https://github.com/tauri-apps/tauri/issues/16811) | Tener en cuenta al implementar varias ventanas |
| 🟡 | Se ignora el archivo o la carpeta indicados al abrir | SideX [#142](https://github.com/Sidenai/sidex/issues/142), SideX [#123](https://github.com/Sidenai/sidex/issues/123), SideX [#141](https://github.com/Sidenai/sidex/issues/141) | Carpeta: comprobado; falta archivo suelto y asociarlo a Windows |
| ✅ | Quedan procesos abiertos al cerrar | Zed [#54856](https://github.com/zed-industries/zed/issues/54856) | Comprobado: ninguno |
| ⬜ | La ventana cambia de sitio en cada cierre | RSCode [#877](https://github.com/rokartur/rscode/issues/877) | Aún no guardamos la posición |
| ⬜ | El zoom con Ctrl + y Ctrl − no funciona | RSCode [#1214](https://github.com/rokartur/rscode/issues/1214), RSCode [#993](https://github.com/rokartur/rscode/issues/993), RSCode [#718](https://github.com/rokartur/rscode/issues/718) | Probar |
| ⬜ | IME (chino, japonés, coreano) se bloquea o se descoloca | Tauri [#15436](https://github.com/tauri-apps/tauri/issues/15436), wry [#1908](https://github.com/tauri-apps/wry/issues/1908), Zed [#40335](https://github.com/zed-industries/zed/issues/40335) | Fallo de WebView2; probar |
| ➖ | La ventana no se redibuja hasta moverla | RSCode [#838](https://github.com/rokartur/rscode/issues/838), RSCode [#1059](https://github.com/rokartur/rscode/issues/1059), RSCode [#905](https://github.com/rokartur/rscode/issues/905), RSCode [#852](https://github.com/rokartur/rscode/issues/852) | Ellos dibujan con motor propio (GPUI) |

## Rendimiento

| | Fallo | Dónde | En Obsidium |
|---|---|---|---|
| ⬜ | Solo la página web usa entre 600 y 900 MB | Terax [#238](https://github.com/crynta/terax-ai/issues/238), SideX [#77](https://github.com/Sidenai/sidex/issues/77), RSCode [#1418](https://github.com/rokartur/rscode/issues/1418) | Primera medida: 374 MB en total, sin optimizar |
| ⬜ | Retraso al escribir que crece con el uso | Terax [#214](https://github.com/crynta/terax-ai/issues/214), Zed [#47137](https://github.com/zed-industries/zed/issues/47137), Zed [#52410](https://github.com/zed-industries/zed/issues/52410) | Medir la latencia |
| ⬜ | Arranque lento | Zed [#49442](https://github.com/zed-industries/zed/issues/49442), Zed [#40516](https://github.com/zed-industries/zed/issues/40516), RSCode [#1038](https://github.com/rokartur/rscode/issues/1038) | Medir con la versión optimizada |
| ⬜ | Windows Defender frena repositorios grandes | Zed [#40475](https://github.com/zed-industries/zed/issues/40475) | Probar con uno grande |
| ⬜ | Una actualización de WebView2 reduce el rendimiento en 4K | WebView2 [#5426](https://github.com/MicrosoftEdge/WebView2Feedback/issues/5426) | Fuera de nuestro control: anotar la versión en cada medición |
| ⬜ | El paquete de idioma retrasa el arranque 20 s y traduce a medias | SideX [#32](https://github.com/Sidenai/sidex/issues/32), SideX [#9](https://github.com/Sidenai/sidex/issues/9), RSCode [#1278](https://github.com/rokartur/rscode/issues/1278) | Probar el de español |

## Distribución

| | Fallo | Dónde | En Obsidium |
|---|---|---|---|
| ⬜ | Windows Defender lo marca como virus | Terax [#843](https://github.com/crynta/terax-ai/issues/843), Terax [#830](https://github.com/crynta/terax-ai/issues/830), Tauri [#2486](https://github.com/tauri-apps/tauri/issues/2486), Zed [#14789](https://github.com/zed-industries/zed/issues/14789) | Firmar el instalador y enviarlo a Microsoft para análisis |
| ⬜ | Falta WebView2 y la app no abre | Tauri [#12929](https://github.com/tauri-apps/tauri/issues/12929), Tauri [#10501](https://github.com/tauri-apps/tauri/issues/10501) | Incluir su instalador |
| ⬜ | La descarga no coincide con el SHA-256 publicado | RSCode [#723](https://github.com/rokartur/rscode/issues/723) | Generar la suma en la misma publicación |
| ⬜ | La actualización deja la app cerrada o rota | Tauri [#16809](https://github.com/tauri-apps/tauri/issues/16809), RSCode [#1491](https://github.com/rokartur/rscode/issues/1491), Zed [#41704](https://github.com/zed-industries/zed/issues/41704) | Probar actualizar desde la versión anterior |

## Errores de proyecto

- **Publicar sin probar.** «¿Pueden probar el programa antes de subirlo?» es de lo
  más comentado en RSCode ([#834](https://github.com/rokartur/rscode/issues/834)):
  varias versiones se cerraban al abrir una carpeta. Antes de cada versión hay que
  abrir la app instalada y recorrer esta lista.
- **Prometer cifras engañosas.** A SideX le reprochan sus «16,4 MB»
  ([#77](https://github.com/Sidenai/sidex/issues/77)). Publicaremos la suma de todos
  los procesos, WebView2 incluido, y cómo se midió.
- **Seguridad al final.** SideX corrigió después el acceso a rutas y la inyección de
  comandos ([#13](https://github.com/Sidenai/sidex/pull/13)). Nuestro servidor exige
  token y origen, y valida cada archivo de una extensión.
- **Silencio.** SideX acumula preguntas sobre si sigue vivo
  ([#101](https://github.com/Sidenai/sidex/issues/101)).
- **Remote-SSH y WSL** son de lo más pedido en RSCode
  ([#28](https://github.com/rokartur/rscode/issues/28)), Zed
  ([#36188](https://github.com/zed-industries/zed/issues/36188)) y SideX
  ([#126](https://github.com/Sidenai/sidex/issues/126)). Nuestra arquitectura
  cliente-servidor lo facilita, pero no está hecho.
