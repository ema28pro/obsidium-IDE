// Lee el JSON de medicion y genera la tabla Markdown y avisos de GitHub.
// Uso: bun|node informe.mjs <resultados.json> <informe.md> [--notices]
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';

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

const stats = (muestras, campo) => {
	const vals = muestras
		.filter((m) => m.valida && typeof m[campo] === 'number' && Number.isFinite(m[campo]))
		.map((m) => m[campo])
		.sort((a, b) => a - b);
	if (vals.length === 0) { return null; }
	const mid = Math.floor(vals.length / 2);
	const mediana = vals.length % 2 === 1 ? vals[mid] : (vals[mid - 1] + vals[mid]) / 2;
	return { mediana, min: vals[0], max: vals[vals.length - 1] };
};

const fmtNum = (n, dec) => n.toFixed(dec);

const fmtCelda = (st, unidad, dec) => {
	if (!st) { return 'sin datos'; }
	const med = fmtNum(st.mediana, dec);
	const min = fmtNum(st.min, dec);
	const max = fmtNum(st.max, dec);
	return `${med} ${unidad} (${min}-${max})`;
};

const metricas = [
	{
		campo: 'ventana_s',
		nombre: 'Primera ventana',
		unidad: 's',
		dec: 2,
		def: 'Tiempo desde el lanzamiento hasta la primera ventana visible con tamano real en el arbol de procesos.',
	},
	{
		campo: 'lista_s',
		nombre: 'Lista',
		unidad: 's',
		dec: 2,
		def: 'Tiempo desde el lanzamiento hasta el inicio de los primeros 2 s seguidos tras la ventana en que el arbol usa menos del 10 % de un nucleo por tramo de 0,5 s.',
	},
	{
		campo: 'cpu_s',
		nombre: 'CPU hasta lista',
		unidad: 's',
		dec: 2,
		def: 'Tiempo de CPU (usuario y kernel) acumulado por todo el arbol de procesos hasta estar lista, incluyendo procesos ya cerrados que se llegaron a ver.',
	},
	{
		campo: 'memoria_mb',
		nombre: 'Memoria privada (60 s)',
		unidad: 'MB',
		dec: 1,
		def: 'Suma del conjunto de trabajo privado (WorkingSetPrivate) del arbol a los 60 s; es la cifra que muestra el Administrador de tareas y no cuenta dos veces la memoria compartida.',
	},
	{
		campo: 'reservada_mb',
		nombre: 'Memoria reservada (60 s)',
		unidad: 'MB',
		dec: 1,
		def: 'Suma de PrivateMemorySize64 (memoria privada comprometida) de los procesos activos del arbol a los 60 s.',
	},
	{
		campo: 'pico_mb',
		nombre: 'Pico de memoria privada',
		unidad: 'MB',
		dec: 1,
		def: 'Mayor suma de conjunto de trabajo privado observada durante la ejecucion sondeando cada segundo o mas.',
	},
	{
		campo: 'reposo_pct',
		nombre: 'CPU en reposo (45-60 s)',
		unidad: '% nucleo',
		dec: 2,
		def: 'Porcentaje medio de un nucleo de CPU consumido por el arbol entre los segundos 45 y 60.',
	},
	{
		campo: 'cierre_s',
		nombre: 'Cierre',
		unidad: 's',
		dec: 2,
		def: 'Tiempo desde el envio de WM_CLOSE a la ventana principal hasta que desaparece el ultimo proceso del arbol.',
	},
	{
		campo: 'procesos',
		nombre: 'Procesos (60 s)',
		unidad: 'procesos',
		dec: 0,
		def: 'Numero de procesos activos pertenecientes al arbol a los 60 s.',
	},
];

const filas = metricas.map((m) => {
	const sObs = stats(obs.muestras, m.campo);
	const sVs = stats(vs.muestras, m.campo);
	return {
		nombre: m.nombre,
		obsTexto: fmtCelda(sObs, m.unidad, m.dec),
		vsTexto: fmtCelda(sVs, m.unidad, m.dec),
		obsMed: sObs ? `${fmtNum(sObs.mediana, m.dec)} ${m.unidad}` : 'sin datos',
		vsMed: sVs ? `${fmtNum(sVs.mediana, m.dec)} ${m.unidad}` : 'sin datos',
		def: m.def,
	};
});

const fmtTam = (prog) => {
	if (typeof prog.descarga_mb !== 'number') { return 'no medida'; }
	return `${fmtNum(prog.descarga_mb, 1)} MB (${prog.descarga_formato})`;
};

const obsDescarga = fmtTam(obs);
const vsDescarga = fmtTam(vs);
const obsInstalado = typeof obs.instalado_mb === 'number' ? `${fmtNum(obs.instalado_mb, 1)} MB` : 'no medida';
const vsInstalado = typeof vs.instalado_mb === 'number' ? `${fmtNum(vs.instalado_mb, 1)} MB` : 'no medida';

const resumenMuestras = (prog) => {
	const total = prog.muestras.length;
	const validas = prog.muestras.filter((m) => m.valida).length;
	const fallos = prog.muestras
		.filter((m) => !m.valida)
		.map((m) => `vuelta ${m.vuelta}: ${m.error || 'fallo sin detalle'}`);
	return fallos.length > 0
		? `${validas}/${total} validas (fallos: ${fallos.join('; ')})`
		: `${validas}/${total} validas`;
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
			`- **Activacion en calentamiento**: Archivos ${archivos}. Obsidium: ${act.obsidium?.metodo || ''}; indicadores: ${obsInd}. VS Code: ${act.vscode?.metodo || ''}; indicadores: ${vsInd}.`
		);
	}

	const diffs = data.extensiones.diferencias_finales || [];
	extDetalles.push(
		diffs.length === 0
			? '- **Integridad tras las vueltas**: Mismo conjunto de extensiones y versiones en ambos editores al terminar (actualizacion automatica desactivada en VS Code via `User/settings.json`; en Obsidium `Machine/settings.json` no aplica al ambito `Application`, verificado al final).'
			: `- **Diferencias de extensiones tras las vueltas**: ${diffs.join('; ')}`
	);
}

const lines = [
	`## Comparativa Obsidium vs VS Code (${perfil})`,
	'',
	'| Metrica | Obsidium | VS Code |',
	'| --- | --- | --- |',
	...filas.map((f) => `| ${f.nombre} | ${f.obsTexto} | ${f.vsTexto} |`),
	`| Descarga | ${obsDescarga} | ${vsDescarga} |`,
	`| Instalado | ${obsInstalado} | ${vsInstalado} |`,
	'',
	'> Aviso: en una maquina virtual sin tarjeta grafica dedicada los tiempos absolutos difieren de los de una PC normal; estas cifras sirven para comparar entre Obsidium y VS Code en igualdad de condiciones, no como valores absolutos.',
	'',
	'### Detalles del entorno',
	'',
	`- **Versiones**: Obsidium \`${obs.version}\`, VS Code \`${vs.version}\``,
	`- **Fecha (UTC)**: \`${data.fecha}\``,
	`- **Maquina**: ${data.maquina.cpu} (${data.maquina.nucleos_logicos} nucleos logicos), ${data.maquina.ram_gb} GB RAM, ${data.maquina.windows}, dibujo ${data.maquina.dibujo}`,
	`- **Muestras**: Obsidium ${resumenMuestras(obs)}; VS Code ${resumenMuestras(vs)}`,
	`- **Carpeta abierta**: \`${data.carpeta}\` (\`${data.carpeta_ruta}\`)`,
	'- **Extensiones de serie**: Cada editor lleva ademas sus extensiones de serie, Copilot incluido.',
	...extDetalles,
	'',
	'### Definicion de las metricas',
	'',
	...metricas.map((m) => `- **${m.nombre}**: ${m.def}`),
	'- **Descarga**: Tamano del archivo comprimido publicado (.7z en Obsidium y .zip en VS Code).',
	'- **Instalado**: Tamano total de la carpeta descomprimida en disco.',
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
