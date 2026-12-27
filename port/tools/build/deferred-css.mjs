import { readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, relative, resolve } from 'node:path';

// Re-empaqueta SOLO los .css exclusivos de cada chunk diferido (sin duplicar los ya incluidos en workbench.css)
// e inyecta su carga dinamica por <link rel="stylesheet"> al ejecutarse el chunk.
export async function injectDeferredCss({ esbuild, src, out, metafile, plugins }) {
	const wbOutKey = Object.keys(metafile.outputs).find(k => k.replaceAll('\\', '/').endsWith('/vs/code/browser/workbench/workbench.js'));
	const wbCssKey = wbOutKey ? metafile.outputs[wbOutKey]?.cssBundle : undefined;
	const wbCssInputs = new Set(Object.keys(metafile.outputs[wbCssKey]?.inputs ?? {}));

	for (const [outRel, info] of Object.entries(metafile.outputs)) {
		if (!outRel.endsWith('.js') || !info.cssBundle || outRel === wbOutKey) {
			continue;
		}
		const cssOutKey = info.cssBundle;
		const cssAbs = resolve(src, cssOutKey);
		const allDeferCss = Object.keys(metafile.outputs[cssOutKey]?.inputs ?? {}).filter(f => f.endsWith('.css'));
		const exclusiveCss = allDeferCss.filter(f => !wbCssInputs.has(f));

		if (exclusiveCss.length === 0) {
			rmSync(cssAbs, { force: true });
			metafile.outputs[cssOutKey].bytes = 0;
			continue;
		}

		const cssEntryOut = relative(out, cssAbs).replaceAll('\\', '/').replace(/\.css$/, '');
		const virtualCss = exclusiveCss.map(f => `@import ${JSON.stringify(resolve(src, f).replaceAll('\\', '/'))};`).join('\n');
		await esbuild.build({
			entryPoints: [{ in: 'obsidium-defer-css:entry', out: cssEntryOut }],
			outdir: out,
			absWorkingDir: src,
			bundle: true,
			minify: true,
			legalComments: 'none',
			logLevel: 'warning',
			loader: { '.ttf': 'file', '.svg': 'file', '.png': 'file', '.sh': 'file' },
			assetNames: 'media/[name]',
			plugins: [
				{
					name: 'obsidium-defer-css',
					setup(build) {
						build.onResolve({ filter: /^obsidium-defer-css:/ }, args => ({ path: args.path, namespace: 'obsidium-defer-css' }));
						build.onLoad({ filter: /.*/, namespace: 'obsidium-defer-css' }, () => ({ contents: virtualCss, loader: 'css', resolveDir: src }));
					},
				},
				...plugins,
			],
		});

		const finalCssBytes = statSync(cssAbs).size;
		metafile.outputs[cssOutKey].bytes = finalCssBytes;

		const jsAbs = resolve(src, outRel);
		const cssRelFromJs = relative(dirname(jsAbs), cssAbs).replaceAll('\\', '/');
		const relHref = cssRelFromJs.startsWith('.') ? cssRelFromJs : `./${cssRelFromJs}`;
		const loaderSnippet = `{const l=document.createElement("link");l.rel="stylesheet";l.href=new URL(${JSON.stringify(relHref)},import.meta.url).href;document.head.appendChild(l);}\n`;
		writeFileSync(jsAbs, loaderSnippet + readFileSync(jsAbs, 'utf8'));
	}
}
