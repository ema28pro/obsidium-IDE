// Lee el JSON de medicion y genera la tabla Markdown y avisos de GitHub.
// Uso: bun|node informe.mjs <resultados.json> <informe.md> [--notices]
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { contarValidas, fmtCelda, fmtNum, fmtValor, stats } from './estadistica.mjs';

const args = process.argv.slice(2);
const emitNotices = args.includes('--notices');
const positional = args.filter((a) => a !== '--notices');
const [jsonPath, outPath] = positional;

if (!jsonPath || !outPath) {
	throw new Error('Uso: informe.mjs <resultados.json> <informe.md> [--notices]');
}

const data = JSON.parse(readFileSync(jsonPath, 'utf8'));
const perfil = data.perfil || 'sin-extensiones';
const obs = data.programas.obsidium;
const vs = data.programas.vscode;

const metricas = [
	{
		campo: 'ventana_s',
		nombre: 'Primera ventana',
		unidad: 's',
		dec: 2,
		def: 'Tiempo desde el lanzamiento hasta la primera ventana visible con tamaño real en el árbol de procesos.',
	},
	{
		campo: 'lista_s',
		nombre: 'Lista',
		unidad: 's',
		dec: 2,
		def: 'Tiempo desde el lanzamiento hasta el inicio de los primeros 2 s seguidos tras la ventana en que el árbol usa menos del 10 % de un núcleo por tramo de 0,5 s.',
	},
	{
		campo: 'cpu_s',
		nombre: 'CPU hasta lista',
		unidad: 's',
		dec: 2,
		def: 'Tiempo de CPU (usuario y kernel) acumulado por todo el árbol de procesos hasta estar lista, incluyendo procesos ya cerrados que se llegaron a ver.',
	},
	{
		campo: 'memoria_mb',
		nombre: 'Memoria privada (60 s)',
		unidad: 'MB',
		dec: 1,
		def: 'Suma del conjunto de trabajo privado (WorkingSetPrivate) del árbol a los 60 s; es la cifra que muestra el Administrador de tareas y no cuenta dos veces la memoria compartida.',
	},
	{
		campo: 'reservada_mb',
		nombre: 'Memoria reservada (60 s)',
		unidad: 'MB',
		dec: 1,
		def: 'Suma de PrivateMemorySize64 (memoria privada comprometida) de los procesos activos del árbol a los 60 s.',
	},
	{
		campo: 'pico_mb',
		nombre: 'Pico de memoria privada',
		unidad: 'MB',
		dec: 1,
		def: 'Mayor suma de conjunto de trabajo privado observada durante la ejecución sondeando cada segundo o más.',
	},
	{
		campo: 'reposo_pct',
		nombre: 'CPU en reposo (45-60 s)',
		unidad: '% núcleo',
		dec: 2,
		def: 'Porcentaje medio de un núcleo de CPU consumido por el árbol entre los segundos 45 y 60.',
	},
	{
		campo: 'reposo_tarde_pct',
		nombre: 'CPU en reposo (90-105 s)',
		unidad: '% núcleo',
		dec: 2,
		def: 'Lo mismo entre los segundos 90 y 105, cuando ya no queda nada del arranque.',
	},
	{
		campo: 'antes_minimizar_mb',
		nombre: 'Memoria antes de minimizar',
		unidad: 'MB',
		dec: 1,
		def: 'Conjunto de trabajo privado a los 105 s, justo antes de minimizar la ventana.',
	},
	{
		campo: 'minimizada_mb',
		nombre: 'Memoria minimizada',
		unidad: 'MB',
		dec: 1,
		def: 'Lo mismo tras 30 s con la ventana minimizada.',
	},
	{
		campo: 'cierre_s',
		nombre: 'Cierre',
		unidad: 's',
		dec: 2,
		def: 'Tiempo desde el envío de WM_CLOSE a la ventana principal hasta que desaparece el último proceso del árbol.',
	},
	{
		campo: 'procesos',
		nombre: 'Procesos (60 s)',
		unidad: 'procesos',
		dec: 0,
		def: 'Número de procesos activos pertenecientes al árbol a los 60 s.',
	},
];

const filas = metricas.map((m) => {
	const sObs = stats(obs.muestras, m.campo);
	const sVs = stats(vs.muestras, m.campo);
	return {
		nombre: m.nombre,
		obsTexto: fmtCelda(sObs, m.unidad, m.dec),
		vsTexto: fmtCelda(sVs, m.unidad, m.dec),
		obsMed: sObs ? fmtValor(sObs.mediana, m.unidad, m.dec) : 'sin datos',
		vsMed: sVs ? fmtValor(sVs.mediana, m.unidad, m.dec) : 'sin datos',
		def: m.def,
	};
});

const fmtTam = (prog) => {
	if (typeof prog.descarga_mb !== 'number') { return 'no medida'; }
	return `${fmtNum(prog.descarga_mb, 1)} MB (${prog.descarga_formato})`;
};

const obsDescarga = fmtTam(obs);
const vsDescarga = fmtTam(vs);
const obsInstalado = typeof obs.instalado_mb === 'number' ? fmtValor(obs.instalado_mb, 'MB', 1) : 'no medida';
const vsInstalado = typeof vs.instalado_mb === 'number' ? fmtValor(vs.instalado_mb, 'MB', 1) : 'no medida';

const resumenMuestras = (prog) => {
	const { validas, total } = contarValidas(prog);
	const fallos = prog.muestras
		.filter((m) => !m.valida)
		.map((m) => `vuelta ${m.vuelta}: ${m.error || 'fallo sin detalle'}`);
	return fallos.length > 0
		? `${validas}/${total} válidas (fallos: ${fallos.join('; ')})`
		: `${validas}/${total} válidas`;
};

const extDetalles = [];
if (data.extensiones) {
	const extLista = (data.extensiones.instaladas || [])
		.map((e) => {
			const plat = e.plataforma && e.plataforma !== 'universal' ? ` (${e.plataforma})` : '';
			const dep = e.principal === false ? ' [dependencia/paquete]' : '';
			return `\`${e.id}\` \`${e.version}\`${plat}${dep}`;
		})
		.join(', ');
	extDetalles.push(`- **Extensiones instaladas (${(data.extensiones.instaladas || []).length})**: ${extLista || 'ninguna'}`);

	const act = data.extensiones.activacion;
	if (act) {
		const archivos = (act.archivos || []).map((a) => `\`${a}\``).join(', ');
		const obsInd = (act.obsidium?.indicadores || []).join(', ') || 'ninguno';
		const vsInd = (act.vscode?.indicadores || []).join(', ') || 'ninguno';
		extDetalles.push(
			`- **Activación en calentamiento**: Archivos ${archivos}. Obsidium: ${act.obsidium?.metodo || ''}; indicadores: ${obsInd}. VS Code: ${act.vscode?.metodo || ''}; indicadores: ${vsInd}.`
		);
	}

	const diffs = data.extensiones.diferencias_finales || [];
	extDetalles.push(
		diffs.length === 0
			? '- **Integridad tras las vueltas**: Mismo conjunto de extensiones y versiones en ambos editores al terminar (actualización automática desactivada en VS Code vía `User/settings.json`; en Obsidium `Machine/settings.json` no aplica al ámbito `Application`, verificado al final).'
			: `- **Diferencias de extensiones tras las vueltas**: ${diffs.join('; ')}`
	);
}

const lines = [
	`## Comparativa Obsidium vs VS Code (${perfil})`,
	'',
	'| Métrica | Obsidium | VS Code |',
	'| --- | --- | --- |',
	...filas.map((f) => `| ${f.nombre} | ${f.obsTexto} | ${f.vsTexto} |`),
	`| Descarga | ${obsDescarga} | ${vsDescarga} |`,
	`| Instalado | ${obsInstalado} | ${vsInstalado} |`,
	'',
	// En una PC propia no hay maquina virtual de la que avisar.
	...(process.env.GITHUB_ACTIONS === 'true' ? [
		'> Aviso: en una máquina virtual sin tarjeta gráfica dedicada los tiempos absolutos difieren de los de una PC normal; estas cifras sirven para comparar entre Obsidium y VS Code en igualdad de condiciones, no como valores absolutos.',
		'',
	] : []),
	'### Detalles del entorno',
	'',
	`- **Versiones**: Obsidium \`${obs.version}\`, VS Code \`${vs.version}\``,
	`- **Fecha (UTC)**: \`${data.fecha}\``,
	`- **Máquina**: ${data.maquina.cpu} (${data.maquina.nucleos_logicos} núcleos lógicos), ${data.maquina.ram_gb} GB RAM, ${data.maquina.windows}, dibujo ${data.maquina.dibujo}`,
	`- **Muestras**: Obsidium ${resumenMuestras(obs)}; VS Code ${resumenMuestras(vs)}`,
	`- **Carpeta abierta**: \`${data.carpeta}\` (\`${data.carpeta_ruta}\`)`,
	'- **Extensiones de serie**: Cada editor lleva además sus extensiones de serie, Copilot incluido.',
	...extDetalles,
	'',
	'### Definición de las métricas',
	'',
	...metricas.map((m) => `- **${m.nombre}**: ${m.def}`),
	'- **Descarga**: Tamaño del archivo comprimido publicado (.7z en Obsidium y .zip en VS Code).',
	'- **Instalado**: Tamaño total de la carpeta descomprimida en disco.',
	'',
];

mkdirSync(dirname(outPath), { recursive: true });
writeFileSync(outPath, lines.join('\n'), 'utf8');

if (emitNotices) {
	for (const f of filas) {
		console.log(`::notice title=Medicion::[${perfil}] ${f.nombre}: Obsidium ${f.obsMed} | VS Code ${f.vsMed}`);
	}
	console.log(`::notice title=Medicion::[${perfil}] Descarga: Obsidium ${obsDescarga} | VS Code ${vsDescarga}`);
	console.log(`::notice title=Medicion::[${perfil}] Instalado: Obsidium ${obsInstalado} | VS Code ${vsInstalado}`);
}
