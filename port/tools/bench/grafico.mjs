// Lee el JSON de medicion y genera los SVG claro y oscuro para el README.
// Uso: bun|node grafico.mjs <resultados.json> <carpeta-salida>
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { contarValidas, fmtNum, fmtValor, stats } from './estadistica.mjs';

const [jsonPath, outDir] = process.argv.slice(2);
if (!jsonPath || !outDir) {
	throw new Error('Uso: grafico.mjs <resultados.json> <carpeta-salida>');
}

const data = JSON.parse(readFileSync(jsonPath, 'utf8'));
const perfil = data.perfil || 'sin-extensiones';
const obs = data.programas.obsidium;
const vs = data.programas.vscode;

const metricas = [
	{ campo: 'memoria_mb', titulo: 'Memoria a los 60 s', unidad: 'MB', dec: 0 },
	{ campo: 'minimizada_mb', titulo: 'Memoria con la ventana minimizada', unidad: 'MB', dec: 0 },
	{ campo: 'cpu_s', titulo: 'Procesador hasta quedar listo', unidad: 's', dec: 2 },
	{ campo: 'lista_s', titulo: 'Tiempo hasta quedar listo', unidad: 's', dec: 2 },
	{ campo: 'ventana_s', titulo: 'Primera ventana', unidad: 's', dec: 2 },
	{ campo: 'cierre_s', titulo: 'Tiempo de cierre', unidad: 's', dec: 2 },
];

const temas = {
	claro: { fondo: '#ffffff', texto: '#191919', sec: '#666666', obs: '#7c5cff', vs: '#8a8f98' },
	oscuro: { fondo: '#0d1117', texto: '#efefef', sec: '#9c9c9c', obs: '#8f74ff', vs: '#7d838d' },
};

const esc = (s) => String(s)
	.replace(/&/g, '&amp;')
	.replace(/</g, '&lt;')
	.replace(/>/g, '&gt;')
	.replace(/"/g, '&quot;')
	.replace(/'/g, '&apos;');

const r = (n) => Number(n.toFixed(1));

// Estima el ancho de una cadena a 13 px para reservar espacio a la derecha.
const anchoTexto13 = (texto) => {
	let px = 0;
	for (const ch of texto) {
		if ('MWmw'.includes(ch)) { px += 11; }
		else if ('.,:;!| '.includes(ch)) { px += 4.5; }
		else if (ch >= 'A' && ch <= 'Z') { px += 9.5; }
		else { px += 8; }
	}
	return Math.ceil(px);
};

const barraPath = (x, y, w, h) => {
	if (w <= 0) { return ''; }
	const rad = 4;
	const rx = Math.min(rad, w);
	const ry = Math.min(rad, h / 2);
	const xR = r(x + w);
	const xC = r(x + w - rx);
	const yT = r(y);
	const yB = r(y + h);
	const yC1 = r(y + ry);
	const yC2 = r(y + h - ry);
	return `M${r(x)},${yT} H${xC} A${r(rx)},${ry} 0 0 1 ${xR},${yC1} V${yC2} A${r(rx)},${ry} 0 0 1 ${xC},${yB} H${r(x)} Z`;
};

const activas = [];
const omitidas = [];
for (const m of metricas) {
	const sObs = stats(obs.muestras, m.campo);
	const sVs = stats(vs.muestras, m.campo);
	if (!sObs || !sVs) {
		omitidas.push(m.titulo);
		continue;
	}
	const valObs = fmtValor(sObs.mediana, m.unidad, m.dec, true);
	const valVs = fmtValor(sVs.mediana, m.unidad, m.dec, true);
	activas.push({
		...m,
		sObs,
		sVs,
		valObs,
		valVs,
		escalaMax: Math.max(sObs.max, sVs.max),
	});
}

const ANCHO = 860;
const PAD_X = 28;
const GAP_COL = 36;
const COL_W = (ANCHO - PAD_X * 2 - GAP_COL) / 2;
const LABEL_W = 70;
const GAP_VAL = 8;
const BAR_H = 14;
const BAR_GAP = 6;
const CELDA_H = 60;
const ROW_GAP = 28;
const GRID_TOP = 90;

const maxValAncho = activas.reduce(
	(acc, m) => Math.max(acc, anchoTexto13(m.valObs), anchoTexto13(m.valVs)),
	0,
);
const valReserva = Math.max(56, maxValAncho + 4);
const barMaxW = Math.max(40, COL_W - LABEL_W - GAP_VAL - valReserva);

const nExt = data.extensiones?.instaladas?.length || 0;
const sufijoExt = nExt > 0
	? `con las mismas ${nExt} extensiones`
	: 'sin extensiones añadidas';
const tituloGeneral = `Obsidium ${obs.version} y VS Code ${vs.version}, ${sufijoExt}`;

const cpu = data.maquina?.cpu || 'desconocido';
const ramVal = data.maquina?.ram_gb;
const ramTxt = typeof ramVal === 'number'
	? `${fmtNum(ramVal, Number.isInteger(ramVal) ? 0 : 1, true)} GB RAM`
	: 'RAM desconocida';
const vObs = contarValidas(obs);
const vVs = contarValidas(vs);
const vueltasTxt = vObs.validas === vVs.validas && vObs.total === vVs.total
	? `${vObs.validas}/${vObs.total} vueltas válidas`
	: `Obsidium ${vObs.validas}/${vObs.total} y VS Code ${vVs.validas}/${vVs.total} vueltas válidas`;
const pieLinea1 = [cpu, ramTxt, vueltasTxt, (data.fecha || '').slice(0, 10)].filter(Boolean).join(' · ');
const pieLinea2 = omitidas.length > 0
	? `Sin datos completos (no dibujadas): ${omitidas.join(', ')}.`
	: '';

const descPartes = ['Menos es mejor.'];
for (const m of activas) {
	const rObs = `${fmtValor(m.sObs.min, m.unidad, m.dec, true)}-${fmtValor(m.sObs.max, m.unidad, m.dec, true)}`;
	const rVs = `${fmtValor(m.sVs.min, m.unidad, m.dec, true)}-${fmtValor(m.sVs.max, m.unidad, m.dec, true)}`;
	descPartes.push(`${m.titulo}: Obsidium ${m.valObs} (rango ${rObs}), VS Code ${m.valVs} (rango ${rVs}).`);
}
if (pieLinea2) { descPartes.push(pieLinea2); }
descPartes.push(`${pieLinea1}.`);
const descTexto = descPartes.join(' ');

const numFilas = Math.ceil(activas.length / 2);
const gridAlto = numFilas > 0 ? numFilas * CELDA_H + (numFilas - 1) * ROW_GAP : 0;
const pieY = GRID_TOP + gridAlto + (numFilas > 0 ? 39 : 15);
const alto = pieY + (pieLinea2 ? 16 : 0) + 22;

const rangoSvg = (xBase, yBar, st, escalaMax, colSec) => {
	const escVal = (v) => (escalaMax > 0 ? (v / escalaMax) * barMaxW : 0);
	const xMin = r(xBase + escVal(st.min));
	const xMax = r(xBase + escVal(st.max));
	const yMid = r(yBar + BAR_H / 2);
	const y1 = r(yMid - 3.5);
	const y2 = r(yMid + 3.5);
	const out = [];
	if (xMax > xMin) {
		out.push(`<line x1="${xMin}" y1="${yMid}" x2="${xMax}" y2="${yMid}" stroke="${colSec}" stroke-width="1.5"/>`);
		out.push(`<line x1="${xMin}" y1="${y1}" x2="${xMin}" y2="${y2}" stroke="${colSec}" stroke-width="1.5"/>`);
	}
	out.push(`<line x1="${xMax}" y1="${y1}" x2="${xMax}" y2="${y2}" stroke="${colSec}" stroke-width="1.5"/>`);
	return out.join('');
};

const filaSvg = (nombre, st, valTexto, colorBarra, yBar, xCol, xBase, escalaMax, c) => {
	const escVal = (v) => (escalaMax > 0 ? (v / escalaMax) * barMaxW : 0);
	const wBar = escVal(st.mediana);
	const xFin = r(xBase + Math.max(wBar, escVal(st.max)));
	const path = barraPath(xBase, yBar, wBar, BAR_H);
	return [
		`<text x="${xCol}" y="${yBar + 11}" font-size="13" fill="${c.texto}">${esc(nombre)}</text>`,
		path ? `<path d="${path}" fill="${colorBarra}"/>` : '',
		rangoSvg(xBase, yBar, st, escalaMax, c.sec),
		`<text x="${r(xFin + GAP_VAL)}" y="${yBar + 11}" font-size="13" fill="${c.texto}">${esc(valTexto)}</text>`,
	].filter(Boolean).join('');
};

const generarSvg = (c) => {
	const bloques = activas.map((m, i) => {
		const col = i % 2;
		const fila = Math.floor(i / 2);
		const xCol = PAD_X + col * (COL_W + GAP_COL);
		const xBase = xCol + LABEL_W;
		const yCelda = GRID_TOP + fila * (CELDA_H + ROW_GAP);
		const yBar1 = yCelda + 26;
		const yBar2 = yBar1 + BAR_H + BAR_GAP;
		return [
			`<text x="${xCol}" y="${yCelda + 13}" font-size="14" font-weight="600" fill="${c.texto}">${esc(m.titulo)}</text>`,
			`<line x1="${xBase}" y1="${yBar1 - 1}" x2="${xBase}" y2="${yBar2 + BAR_H + 1}" stroke="${c.sec}" stroke-opacity="0.35" stroke-width="1"/>`,
			filaSvg('Obsidium', m.sObs, m.valObs, c.obs, yBar1, xCol, xBase, m.escalaMax, c),
			filaSvg('VS Code', m.sVs, m.valVs, c.vs, yBar2, xCol, xBase, m.escalaMax, c),
		].join('\n    ');
	});

	const pie2Svg = pieLinea2
		? `\n  <text x="${PAD_X}" y="${pieY + 16}" font-size="11" fill="${c.sec}">${esc(pieLinea2)}</text>`
		: '';

	return [
		`<svg xmlns="http://www.w3.org/2000/svg" width="${ANCHO}" height="${alto}" viewBox="0 0 ${ANCHO} ${alto}" role="img" aria-labelledby="titulo desc" font-family="-apple-system, 'Segoe UI', sans-serif">`,
		`  <title id="titulo">${esc(tituloGeneral)}</title>`,
		`  <desc id="desc">${esc(descTexto)}</desc>`,
		`  <rect width="${ANCHO}" height="${alto}" fill="${c.fondo}"/>`,
		`  <text x="${PAD_X}" y="42" font-size="18" font-weight="600" fill="${c.texto}">${esc(tituloGeneral)}</text>`,
		`  <text x="${PAD_X}" y="62" font-size="13" fill="${c.sec}">Menos es mejor. Barra: valor central de las vueltas; línea: mínimo y máximo.</text>`,
		...bloques.map((b) => `  <g>\n    ${b}\n  </g>`),
		`  <text x="${PAD_X}" y="${pieY}" font-size="11" fill="${c.sec}">${esc(pieLinea1)}</text>${pie2Svg}`,
		'</svg>',
		'',
	].join('\n');
};

mkdirSync(outDir, { recursive: true });
for (const [nombreTema, c] of Object.entries(temas)) {
	writeFileSync(join(outDir, `${perfil}-${nombreTema}.svg`), generarSvg(c), 'utf8');
}
