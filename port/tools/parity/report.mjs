// Compara resultados JSONL de VS Code y Obsidium y genera tabla y report.md.
import fs from 'node:fs';
import path from 'node:path';

export function readJsonl(filePath) {
  if (!fs.existsSync(filePath)) return [];
  const lines = fs.readFileSync(filePath, 'utf8').split(/\r?\n/).filter(Boolean);
  const items = [];
  for (const line of lines) {
    try { items.push(JSON.parse(line)); } catch {}
  }
  return items;
}

function firstLine(text) {
  if (!text) return '';
  return String(text).split(/\r?\n/)[0].trim().slice(0, 180);
}

function indexByKey(items) {
  const map = new Map();
  for (const item of items) {
    map.set(`${item.file}::${item.title}`, item);
  }
  return map;
}

export function generateReport(parityDir, sides) {
  const hasVscode = sides.includes('vscode') || fs.existsSync(path.join(parityDir, 'vscode.jsonl'));
  const hasObsidium = sides.includes('obsidium') || fs.existsSync(path.join(parityDir, 'obsidium.jsonl'));

  const vsItems = hasVscode ? readJsonl(path.join(parityDir, 'vscode.jsonl')) : [];
  const obItems = hasObsidium ? readJsonl(path.join(parityDir, 'obsidium.jsonl')) : [];
  const vsMap = indexByKey(vsItems);
  const obMap = indexByKey(obItems);

  const files = [...new Set([...vsItems.map((x) => x.file), ...obItems.map((x) => x.file)])].sort();
  const bothFailed = [];
  const regressions = [];

  for (const [key, vs] of vsMap.entries()) {
    const ob = obMap.get(key);
    if (vs.state === 'failed' && ob?.state === 'failed') {
      bothFailed.push({ file: vs.file, title: vs.title, vsErr: firstLine(vs.error), obErr: firstLine(ob.error) });
    } else if (vs.state === 'passed' && (!ob || ob.state !== 'passed')) {
      regressions.push({
        file: vs.file,
        title: vs.title,
        reason: ob ? `${ob.state}: ${firstLine(ob.error)}` : 'never ran',
      });
    }
  }

  const bothFailedSet = new Set(bothFailed.map((x) => `${x.file}::${x.title}`));

  const rows = [];
  let sumVsPass = 0, sumVsTot = 0, sumObPass = 0, sumObTot = 0;
  for (const file of files) {
    const vf = vsItems.filter((x) => x.file === file && !bothFailedSet.has(`${x.file}::${x.title}`));
    const of = obItems.filter((x) => x.file === file && !bothFailedSet.has(`${x.file}::${x.title}`));
    const bf = bothFailed.filter((x) => x.file === file).length;
    const vp = vf.filter((x) => x.state === 'passed').length;
    const op = of.filter((x) => x.state === 'passed').length;
    sumVsPass += vp; sumVsTot += vf.length;
    sumObPass += op; sumObTot += of.length;
    rows.push({ file, vs: `${vp}/${vf.length}`, ob: `${op}/${of.length}`, bf });
  }

  const md = [];
  md.push('# Parity Report\n');
  md.push('| File | VS Code | Obsidium | Both failed |');
  md.push('| --- | ---: | ---: | ---: |');
  for (const r of rows) {
    md.push(`| ${r.file} | ${r.vs} | ${r.ob} | ${r.bf} |`);
  }
  md.push(`| **Total** | **${sumVsPass}/${sumVsTot}** | **${sumObPass}/${sumObTot}** | **${bothFailed.length}** |`);

  if (sides.includes('vscode') && sides.includes('obsidium')) {
    md.push('\n## Passed in VS Code, failed or missing in Obsidium\n');
    if (regressions.length === 0) {
      md.push('None.');
    } else {
      for (const r of regressions) {
        md.push(`- \`${r.file}\` | ${r.title} -> ${r.reason}`);
      }
    }
    md.push('\n## Failed on both sides (excluded from score)\n');
    if (bothFailed.length === 0) {
      md.push('None.');
    } else {
      for (const b of bothFailed) {
        md.push(`- \`${b.file}\` | ${b.title} -> VS Code: ${b.vsErr} | Obsidium: ${b.obErr}`);
      }
    }
  } else {
    // Resumen de fallos cuando corre un solo lado.
    const items = sides.includes('obsidium') ? obItems : vsItems;
    const failed = items.filter((x) => x.state === 'failed');
    md.push(`\n## Failed (${sides[0]})\n`);
    if (failed.length === 0) md.push('None.');
    for (const f of failed) {
      md.push(`- \`${f.file}\` | ${f.title} -> ${firstLine(f.error)}`);
    }
  }

  const text = md.join('\n') + '\n';
  fs.writeFileSync(path.join(parityDir, 'report.md'), text);
  console.log('\n' + text);
  return { rows, regressions, bothFailed };
}
