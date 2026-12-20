import type { GraphEdge, GraphNode } from "./api";

interface GNode {
  id: string;
  label: string;
  degree: number;
  x: number;
  y: number;
  vx: number;
  vy: number;
  fixed: boolean;
}

/**
 * Grafo interactivo del vault en un <canvas> con simulación de fuerzas
 * (repulsión + muelles + gravedad). Sin dependencias externas.
 */
export class GraphView {
  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private nodes: GNode[] = [];
  private nodeById = new Map<string, GNode>();
  private edges: [GNode, GNode][] = [];
  private running = false;
  private raf = 0;
  private drag: GNode | null = null;
  private dragged = false;
  private hover: GNode | null = null;
  private onOpen: (path: string) => void;
  private onClose: () => void;

  constructor(
    canvas: HTMLCanvasElement,
    hooks: { open: (path: string) => void; close: () => void }
  ) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d")!;
    this.onOpen = hooks.open;
    this.onClose = hooks.close;

    canvas.addEventListener("pointerdown", (e) => this.onDown(e));
    window.addEventListener("pointermove", (e) => this.onMove(e));
    window.addEventListener("pointerup", () => this.onUp());
    canvas.addEventListener("mousemove", (e) => this.onHover(e));
  }

  show(index: { nodes: GraphNode[]; edges: GraphEdge[] }) {
    const overlay = document.getElementById("graph-overlay")!;
    overlay.classList.remove("hidden");
    this.resize();
    this.build(index);
    if (!this.running) {
      this.running = true;
      this.loop();
    }
  }

  hide() {
    document.getElementById("graph-overlay")!.classList.add("hidden");
    this.running = false;
    cancelAnimationFrame(this.raf);
  }

  update(index: { nodes: GraphNode[]; edges: GraphEdge[] }) {
    if (document.getElementById("graph-overlay")!.classList.contains("hidden")) return;
    this.build(index);
  }

  private build(index: { nodes: GraphNode[]; edges: GraphEdge[] }) {
    const w = this.canvas.width;
    const h = this.canvas.height;
    const prev = this.nodeById;
    this.nodes = index.nodes.map((n, i) => {
      const old = prev.get(n.id);
      const angle = (i / Math.max(1, index.nodes.length)) * Math.PI * 2;
      return {
        id: n.id,
        label: n.label,
        degree: n.degree,
        x: old?.x ?? w / 2 + Math.cos(angle) * w * 0.3,
        y: old?.y ?? h / 2 + Math.sin(angle) * h * 0.3,
        vx: 0,
        vy: 0,
        fixed: false,
      };
    });
    this.nodeById = new Map(this.nodes.map((n) => [n.id, n]));
    this.edges = [];
    for (const e of index.edges) {
      const a = this.nodeById.get(e.source);
      const b = this.nodeById.get(e.target);
      if (a && b) this.edges.push([a, b]);
    }
  }

  private resize() {
    this.canvas.width = this.canvas.clientWidth * devicePixelRatio;
    this.canvas.height = this.canvas.clientHeight * devicePixelRatio;
  }

  private loop = () => {
    if (!this.running) return;
    this.tick();
    this.draw();
    this.raf = requestAnimationFrame(this.loop);
  };

  private tick() {
    const nodes = this.nodes;
    const w = this.canvas.width;
    const h = this.canvas.height;
    // Repulsión O(n²) — suficiente hasta ~800 notas.
    for (let i = 0; i < nodes.length; i++) {
      const a = nodes[i];
      for (let j = i + 1; j < nodes.length; j++) {
        const b = nodes[j];
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let d2 = dx * dx + dy * dy;
        if (d2 < 1) {
          dx = (Math.random() - 0.5) * 2;
          dy = (Math.random() - 0.5) * 2;
          d2 = 4;
        }
        if (d2 > 90000) continue; // corta a distancia lejana
        const f = 26000 / d2;
        const d = Math.sqrt(d2);
        const fx = (dx / d) * f;
        const fy = (dy / d) * f;
        a.vx -= fx;
        a.vy -= fy;
        b.vx += fx;
        b.vy += fy;
      }
    }
    // Muelles
    for (const [a, b] of this.edges) {
      const dx = b.x - a.x;
      const dy = b.y - a.y;
      const d = Math.hypot(dx, dy) || 1;
      const f = (d - 110) * 0.02;
      a.vx += (dx / d) * f;
      a.vy += (dy / d) * f;
      b.vx -= (dx / d) * f;
      b.vy -= (dy / d) * f;
    }
    // Gravedad + integración
    for (const n of nodes) {
      n.vx += ((w / 2 - n.x) * 0.004) / devicePixelRatio;
      n.vy += ((h / 2 - n.y) * 0.004) / devicePixelRatio;
      if (n.fixed) {
        n.vx = 0;
        n.vy = 0;
        continue;
      }
      n.vx *= 0.85;
      n.vy *= 0.85;
      n.x += Math.max(-30, Math.min(30, n.vx));
      n.y += Math.max(-30, Math.min(30, n.vy));
    }
  }

  private draw() {
    const ctx = this.ctx;
    const { width: w, height: h } = this.canvas;
    ctx.clearRect(0, 0, w, h);
    const dpr = devicePixelRatio;

    ctx.strokeStyle = "rgba(140,140,160,0.30)";
    ctx.lineWidth = 1 * dpr;
    ctx.beginPath();
    for (const [a, b] of this.edges) {
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
    }
    ctx.stroke();

    for (const n of this.nodes) {
      const r = (5 + Math.min(9, n.degree * 1.2)) * dpr;
      const isHover = n === this.hover;
      ctx.beginPath();
      ctx.arc(n.x, n.y, r, 0, Math.PI * 2);
      ctx.fillStyle = isHover ? "#d6c7ff" : n.degree > 3 ? "#a78bfa" : "#7c6cd9";
      ctx.fill();
      ctx.fillStyle = "#cfcae0";
      ctx.font = `${11 * dpr}px "Segoe UI", sans-serif`;
      ctx.textAlign = "center";
      if (isHover || this.nodes.length < 140 || n.degree > 2) {
        ctx.fillText(n.label, n.x, n.y + r + 12 * dpr);
      }
    }
  }

  private pick(px: number, py: number): GNode | null {
    const dpr = devicePixelRatio;
    let best: GNode | null = null;
    let bestD = Infinity;
    for (const n of this.nodes) {
      const d = Math.hypot(n.x - px, n.y - py);
      if (d < 16 * dpr && d < bestD) {
        best = n;
        bestD = d;
      }
    }
    return best;
  }

  private evtPos(e: PointerEvent | MouseEvent): [number, number] {
    const rect = this.canvas.getBoundingClientRect();
    return [(e.clientX - rect.left) * devicePixelRatio, (e.clientY - rect.top) * devicePixelRatio];
  }

  private onDown(e: PointerEvent) {
    const [x, y] = this.evtPos(e);
    this.drag = this.pick(x, y);
    this.dragged = false;
    if (this.drag) {
      this.drag.fixed = true;
      this.canvas.setPointerCapture(e.pointerId);
    }
  }

  private onMove(e: PointerEvent) {
    if (!this.drag) return;
    const [x, y] = this.evtPos(e);
    this.drag.x = x;
    this.drag.y = y;
    this.dragged = true;
  }

  private onUp() {
    if (this.drag) {
      this.drag.fixed = false;
      if (!this.dragged) this.onOpen(this.drag.id);
      this.drag = null;
    }
  }

  private onHover(e: MouseEvent) {
    const [x, y] = this.evtPos(e);
    this.hover = this.pick(x, y);
    this.canvas.style.cursor = this.hover ? "pointer" : "default";
  }

  requestClose() {
    this.onClose();
  }
}
