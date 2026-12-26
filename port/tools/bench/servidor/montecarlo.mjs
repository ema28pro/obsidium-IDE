// Compara versiones del servidor con casos al azar hasta que el resultado se estabiliza.
// En cada vuelta todas reciben el mismo caso, en orden al azar, y se compara el cociente con `main`.
// Uso: node montecarlo.mjs <escenario> <carpeta con los .exe> <carpeta con ripgrep> <proyecto> <minutos>
import { spawn } from 'node:child_process';
import { appendFileSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';

const [escenario, exes, rg, proyecto, minutos] = process.argv.slice(2);
const VERSIONES = ['main', 'division', 'arreglos'];
// Margen que se pide al intervalo de confianza del 95 %.
const MARGEN = { pico: 0.01, total: 0.01, ms: 0.02, ciclos: 0.02 };
const [MINIMO, CADA, SEGUIDAS, CALENTAR] = [200, 25, 4, 10];

const programas = Object.fromEntries(VERSIONES.map(version => {
	const carpeta = mkdtempSync(join(tmpdir(), `medir-${version}-`));
	const hijo = spawn(join(exes, `${version}.exe`), [escenario, carpeta, rg, proyecto], { stdio: ['pipe', 'pipe', 'pipe'] });
	let errores = '';
	hijo.stderr.on('data', texto => { errores = (errores + texto).slice(-1500); });
	const cerrado = new Promise(resolve => hijo.on('close', resolve));
	hijo.stdin.on('error', () => { });
	const lineas = createInterface({ input: hijo.stdout })[Symbol.asyncIterator]();
	return [version, {
		medir: async semilla => {
			hijo.stdin.write(`${semilla}\n`);
			const { value, done } = await lineas.next();
			if (done) { throw new Error(`${version} termino en la semilla ${semilla} con ${await cerrado}: ${errores}`); }
			return JSON.parse(value);
		},
		cerrar: () => hijo.stdin.end(),
	}];
}));

/** Media y margen de los logaritmos de los cocientes, sin guardar la lista. */
class Cociente {
	n = 0; media = 0; suma = 0; seguidas = 0;
	anotar(valor) {
		this.n++;
		const antes = valor - this.media;
		this.media += antes / this.n;
		this.suma += antes * (valor - this.media);
	}
	get margen() { return 1.96 * Math.sqrt(this.suma / (this.n - 1) / this.n); }
}
const cocientes = {};
const valores = {};
for (const metrica in MARGEN) {
	cocientes[metrica] = { division: new Cociente(), arreglos: new Cociente() };
	valores[metrica] = { main: [], arreglos: [] };
}

const fin = Date.now() + Number(minutos) * 60_000;
const recorrido = [];
let [vuelta, descartadas, estable] = [0, 0, false];
while (!estable && Date.now() < fin) {
	const semilla = 1 + vuelta++;
	const orden = VERSIONES.map(version => [Math.random(), version]).sort((a, b) => a[0] - b[0]);
	const caso = {};
	try {
		for (const [, version] of orden) { caso[version] = await programas[version].medir(semilla); }
	} catch (error) {
		// Lo medido hasta aqui se publica igual, como no estable.
		console.log(`::error title=Montecarlo ${escenario}::${error.message.replaceAll('%', '%25').replaceAll('\r', '').replaceAll('\n', '%0A')}`);
		process.exitCode = 1;
		estable = false;
		break;
	}
	if (vuelta <= CALENTAR) { continue; }
	if (VERSIONES.some(version => caso[version].error)) { descartadas++; continue; }
	for (const metrica in MARGEN) {
		for (const version of ['division', 'arreglos']) { cocientes[metrica][version].anotar(Math.log(caso[version][metrica] / caso.main[metrica])); }
		for (const version of ['main', 'arreglos']) { valores[metrica][version].push(caso[version][metrica]); }
	}
	const { n } = cocientes.ms.arreglos;
	if (n < MINIMO || n % CADA) { continue; }
	estable = true;
	for (const metrica in MARGEN) {
		for (const cociente of Object.values(cocientes[metrica])) {
			cociente.seguidas = cociente.margen < MARGEN[metrica] ? cociente.seguidas + 1 : 0;
			estable &&= cociente.seguidas >= SEGUIDAS;
		}
	}
	recorrido.push({ n, ...Object.fromEntries(Object.keys(MARGEN).map(metrica => [metrica, [cocientes[metrica].arreglos.media, cocientes[metrica].arreglos.margen]])) });
}
for (const programa of Object.values(programas)) { programa.cerrar(); }

const mediana = lista => lista.sort((a, b) => a - b)[lista.length >> 1];
const cambio = ({ media, margen }) => [(Math.exp(media) - 1) * 100, (Math.exp(media - margen) - 1) * 100, (Math.exp(media + margen) - 1) * 100].map(valor => Number(valor.toFixed(2)));
const resultado = { escenario, casos: cocientes.ms.arreglos.n, descartadas, estable, metricas: {} };
for (const metrica in MARGEN) {
	const { division, arreglos } = cocientes[metrica];
	resultado.metricas[metrica] = {
		main: mediana(valores[metrica].main), arreglos: mediana(valores[metrica].arreglos),
		cambio: cambio(arreglos), division: cambio(division),
		estable: arreglos.seguidas >= SEGUIDAS && division.seguidas >= SEGUIDAS,
	};
}
writeFileSync(`montecarlo-${escenario}.json`, JSON.stringify({ ...resultado, recorrido }, null, '\t'));
console.log(`::notice title=Montecarlo ${escenario}::${JSON.stringify(resultado)}`);
const filas = Object.entries(resultado.metricas).map(([metrica, m]) => `| ${metrica} | ${Math.round(m.main * 100) / 100} | ${Math.round(m.arreglos * 100) / 100} | ${m.cambio[0]} % (${m.cambio[1]} a ${m.cambio[2]}) | ${m.division[0]} % (${m.division[1]} a ${m.division[2]}) | ${m.estable ? 'si' : 'no'} |`);
const informe = `### ${escenario}: ${resultado.casos} casos, ${descartadas} descartados\n\n| | main (mediana) | arreglos (mediana) | arreglos / main | division / main | estable |\n|---|---|---|---|---|---|\n${filas.join('\n')}\n`;
console.log(informe);
if (process.env.GITHUB_STEP_SUMMARY) { appendFileSync(process.env.GITHUB_STEP_SUMMARY, informe); }
