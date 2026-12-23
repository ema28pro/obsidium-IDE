// Funciones comunes de estadistica y formato para informe y grafico.

export const stats = (muestras, campo) => {
	const vals = (muestras || [])
		.filter((m) => m.valida && typeof m[campo] === 'number' && Number.isFinite(m[campo]))
		.map((m) => m[campo])
		.sort((a, b) => a - b);
	if (vals.length === 0) { return null; }
	const mid = Math.floor(vals.length / 2);
	const mediana = vals.length % 2 === 1 ? vals[mid] : (vals[mid - 1] + vals[mid]) / 2;
	return { mediana, min: vals[0], max: vals[vals.length - 1] };
};

export const fmtNum = (n, dec, sepMiles = false) => {
	const fixed = n.toFixed(dec);
	if (!sepMiles) { return fixed; }
	const [ent, frac] = fixed.split('.');
	const entFmt = ent.replace(/\B(?=(\d{3})+(?!\d))/g, '.');
	return frac !== undefined ? `${entFmt},${frac}` : entFmt;
};

export const fmtValor = (n, unidad, dec, sepMiles = false) => `${fmtNum(n, dec, sepMiles)} ${unidad}`;

export const fmtCelda = (st, unidad, dec) => {
	if (!st) { return 'sin datos'; }
	return `${fmtNum(st.mediana, dec)} ${unidad} (${fmtNum(st.min, dec)}-${fmtNum(st.max, dec)})`;
};

export const contarValidas = (prog) => {
	const muestras = prog?.muestras || [];
	return {
		validas: muestras.filter((m) => m.valida).length,
		total: muestras.length,
	};
};
