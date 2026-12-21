import fs from "node:fs";
const s = fs.readFileSync("index.html", "utf8");
const lines = s.split("\n");
lines.forEach((l, i) => {
  if (/welcome|id="app"/.test(l)) console.log(`${i + 1}: ${l.trim().slice(0, 80)}`);
});
