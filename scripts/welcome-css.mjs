import fs from "node:fs";
let s = fs.readFileSync("src/style.css", "utf8");
if (!s.includes(".welcome-tab")) {
  s += `

/* Pestaña Bienvenido (dentro del editor, estilo VSCode) */
#welcome-tab {
  position: absolute;
  inset: 0;
  overflow: auto;
  background: var(--bg);
  z-index: 6;
  display: flex;
  align-items: flex-start;
  justify-content: center;
}
.wt-inner { max-width: 560px; padding: 40px 30px; text-align: center; }
.wt-logo {
  width: 64px; height: 64px; margin: 0 auto 12px;
  border-radius: 16px;
  background: linear-gradient(135deg, #7c5cff, #a78bfa);
  color: #fff; font-size: 36px; font-weight: 700; line-height: 64px;
}
.wt-inner h1 { font-size: 26px; margin: 0 0 18px; }
.wt-actions { display: flex; gap: 10px; justify-content: center; margin-bottom: 22px; }
.wt-primary {
  padding: 10px 22px; font-size: 14px; border: none; border-radius: 6px;
  background: var(--accent); color: #fff; cursor: pointer;
}
.wt-primary:hover { background: #1080d0; }
#wt-open-notes {
  padding: 10px 18px; font-size: 13px; border: 1px solid var(--border);
  border-radius: 6px; background: var(--bg-alt); color: var(--fg); cursor: pointer;
}
#wt-open-notes:hover { background: #2a2d2e; }
.wt-section { text-align: left; font-size: 11px; letter-spacing: .5px; color: var(--fg-dim); margin: 18px 0 6px; }
.wt-recents { display: flex; flex-direction: column; gap: 6px; }
.wt-recent {
  display: flex; justify-content: space-between; gap: 14px; align-items: baseline;
  padding: 8px 12px; background: var(--bg-alt); border: 1px solid var(--border);
  border-radius: 6px; cursor: pointer; text-align: left; color: var(--fg); font-size: 13px;
}
.wt-recent:hover { border-color: var(--accent); background: #2a2d2e; }
.wt-recent span:first-child { font-weight: 600; }
.wt-path { color: var(--fg-dim); font-size: 11.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.wt-empty { color: var(--fg-dim); font-size: 12px; padding: 8px 0; text-align: left; }
.wt-links { display: flex; flex-direction: column; gap: 4px; }
.wt-link {
  text-align: left; background: transparent; border: none; color: #4daafc;
  cursor: pointer; padding: 5px 8px; border-radius: 4px; font-size: 13px;
}
.wt-link:hover { background: #2a2d2e; }
.wt-hint { color: var(--fg-dim); font-size: 12px; margin-top: 22px; }
`;
  fs.writeFileSync("src/style.css", s);
  console.log("CSS welcome-tab añadido");
} else console.log("ya existía");
