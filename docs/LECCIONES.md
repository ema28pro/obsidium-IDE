# Lecciones de otros editores

Fallos reales de proyectos parecidos, sacados de sus issues y pull requests el
21-12-2026, y qué hacemos nosotros. Se leyeron los más comentados de cada
proyecto, no todos. «Comprobado» quiere decir probado en Obsidium.

## Los que nos afectan

| Fallo | Dónde | En Obsidium |
|---|---|---|
| Doble barra de título en Windows | SideX [#93](https://github.com/Sidenai/sidex/issues/93) | Corrección escrita, sin comprobar |
| Claude Code no se puede instalar | SideX [#121](https://github.com/Sidenai/sidex/issues/121) | Se ejecuta; falta instalarla desde el panel |
| Se instala la extensión de otro sistema operativo | SideX [#122](https://github.com/Sidenai/sidex/pull/122), [#105](https://github.com/Sidenai/sidex/pull/105) | Elegimos la plataforma y hay pruebas; falta con una extensión nativa real |
| No se puede desinstalar una extensión | SideX [#58](https://github.com/Sidenai/sidex/issues/58), [#98](https://github.com/Sidenai/sidex/issues/98) | Falta probarlo desde la interfaz |
| Pegar no funciona en paneles web, como el chat de Claude Code | RSCode [#1296](https://github.com/rokartur/rscode/pull/1296) | Falta probar, también con imágenes |
| Una carpeta sin confianza ejecuta extensiones bloqueadas | RSCode [#1347](https://github.com/rokartur/rscode/pull/1347), [#1367](https://github.com/rokartur/rscode/pull/1367) | Lo decide el workbench original; falta una prueba propia |
| AltGr (`@`, `#`, `{` en teclado español) y Ctrl+C en el terminal | RSCode [#1460](https://github.com/rokartur/rscode/pull/1460), [#1425](https://github.com/rokartur/rscode/pull/1425) | Falta probar |
| Mayúsculas de la unidad y rutas `\\?\` rompen Git, búsqueda y archivos | RSCode [#1459](https://github.com/rokartur/rscode/pull/1459) | Falta probar |
| «Nueva ventana» no hace nada | SideX [#81](https://github.com/Sidenai/sidex/issues/81), [#108](https://github.com/Sidenai/sidex/issues/108) | Falta probar |
| Abrir un archivo o carpeta desde Windows lo ignora | SideX [#142](https://github.com/Sidenai/sidex/issues/142) | Carpeta: comprobado. Archivo suelto: falta |
| Arrastrar archivos a la ventana no funciona | SideX [#31](https://github.com/Sidenai/sidex/issues/31) | Falta probar |
| Los temas de iconos salen vacíos | SideX [#119](https://github.com/Sidenai/sidex/issues/119) | Falta probar con uno de Open VSX |
| Quedan procesos abiertos al cerrar | Zed [#54856](https://github.com/zed-industries/zed/issues/54856) | Comprobado: no queda ninguno |
| El idioma instalado retrasa el arranque 20 s y traduce a medias | SideX [#32](https://github.com/Sidenai/sidex/issues/32) | Falta probar con el paquete de español |
| La interfaz se congela en Windows | RSCode [#838](https://github.com/rokartur/rscode/issues/838) | Su motor gráfico es otro (GPUI); no debería afectarnos |

## Errores de proyecto

- **Prometer cifras engañosas.** A SideX le reprochan comparar «16,4 MB» con los
  797,8 MB de VS Code cuando un usuario mide más de 500 MB en uso
  ([#77](https://github.com/Sidenai/sidex/issues/77)). Publicaremos la suma de
  todos los procesos, WebView2 incluido, y cómo se midió.
- **Reescribir el extension host.** SideX usa uno propio y acumula extensiones con
  comandos que no existen ([#95](https://github.com/Sidenai/sidex/issues/95),
  [#54](https://github.com/Sidenai/sidex/pull/54)). Usamos el original de VS Code.
- **Seguridad al final.** SideX tuvo que corregir después el acceso a rutas y la
  inyección de comandos ([#13](https://github.com/Sidenai/sidex/pull/13)). Nuestro
  servidor exige token y origen, y valida cada archivo de una extensión.
- **Silencio.** Dos issues de SideX preguntan si sigue vivo
  ([#101](https://github.com/Sidenai/sidex/issues/101),
  [#115](https://github.com/Sidenai/sidex/issues/115)).
- **Dejar Remote-SSH para después sin decirlo.** Es lo más pedido en RSCode
  ([#28](https://github.com/rokartur/rscode/issues/28)). Nuestra arquitectura
  cliente-servidor lo facilita, pero no está hecho.

DSCode, TauCode, Veyra, Codetta y Fluxel tienen pocos issues de usuarios; de ahí
salió poco. De Codetta: probar archivos que no sean UTF-8
([#3](https://github.com/getcodetta/codetta/issues/3)) y que ocultar el panel no
pierda el terminal ([#4](https://github.com/getcodetta/codetta/issues/4)).
