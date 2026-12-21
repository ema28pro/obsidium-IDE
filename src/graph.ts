import type { GraphEdge, GraphNode } from "./api";

interface GNode {
  id: string;
  label: string;
  degree: number;
  x: number;
  y: number;
  vx: number;
  vy: number;
}

const GOLDEN_ANGLE = Math.PI * (3 - Math.sqrt(5));

/**
 * Grafo interactivo del vault en un <canvas> con simulación de fuerzas
 * (repulsión + muelles + gravedad) con *alpha cooling*: la simulación arranca
 * suave y se detiene sola al asentarse, así que soporta vaults grandes sin
 * consumir CPU para siempre.
 */
export class GraphView {
  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private nodes: GNode[] = [];
  private nodeById = new Map<string, GNode>();
  private edges: [GNode, GNode][] = [];
  private running = false;
  private raf = 0;
  private alpha = 1;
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
    this.start(1);
  }

  hide() {
    document.getElementById("graph-overlay")!.classList.add("hidden");
    this.running = false;
    cancelAnimationFrame(this.raf);
  }

  update(index: { nodes: GraphNode[]; edges: GraphEdge[] }) {
    if (document.getElementById("graph-overlay")!.classList.contains("hidden")) return;
    this.build(index);
    this.start(0.35); // re-relaja suave preservando posiciones
  }

  private build(index: { nodes: GraphNode[]; edges: GraphEdge[] }) {
    const w = this.canvas.width;
    const h = this.canvas.height;
    const prev = this.nodeById;
    const n = index.nodes.length;
    const cx = w / 2;
    const cy = h / 2;
    const R = 0.42 * Math.min(w, h);

    // Layout inicial: espiral de ángulo dorado (uniforme en el disco).
    this.nodes = index.nodes.map((nd, i) => {
      const old = prev.get(nd.id);
      if (old) return old; // conserva la posición al actualizar
      const r = R * Math.sqrt((i + 1) / n);
      const theta = i * GOLDEN_ANGLE;
      return {
        id: nd.id,
        label: nd.label,
        degree: nd.degree,
        x: cx + r * Math.cos(theta),
        y: cy + r * Math.sin(theta),
        vx: 0,
        vy: 0,
      };
    });
    this.nodeById = new Map(this.nodes.map((nd) => [nd.id, nd]));
    this.edges = [];
    for (const e of index.edges) {
      const a = this.nodeById.get(e.source);
      const b = this.nodeById.get(e.target);
      if (a && b) this.edges.push([a, b]);
    }
  }

  private start(initialAlpha: number) {
    this.alpha = initialAlpha;
    if (this.running) return;
    this.running = true;
    this.raf = requestAnimationFrame(this.loop);
  }

  private resize() {
    this.canvas.width = this.canvas.clientWidth * devicePixelRatio;
    this.canvas.height = this.canvas.clientHeight * devicePixelRatio;
  }

  private loop = () => {
    if (!this.running) return;
    this.tick();
    this.draw();
    if (this.alpha <= 0) {
      this.running = false; // asentado: dejamos de animar (CPU 0)
      return;
    }
    this.raf = requestAnimationFrame(this.loop);
  };

  private tick() {
    const nodes = this.nodes;
    const w = this.canvas.width;
    const h = this.canvas.height;
    const dpr = devicePixelRatio;
    const rest = 100 * dpr; // longitud de reposo de los muelles
    const repulseK = 26000 * dpr * dpr;
    this.alpha = Math.max(0, this.alpha - 0.004); // ~250 frames
    const a = this.alpha * this.alpha;

    // Repulsión O(n²) con corte a distancia lejana.
    for (let i = 0; i < nodes.length; i++) {
      const p = nodes[i];
      for (let j = i + 1; j < nodes.length; j++) {
        const q = nodes[j];
        let dx = q.x - p.x;
        let dy = q.y - p.y;
        let d2 = dx * dx + dy * dy;
        if (d2 < 25 * dpr * dpr) {
          dx = (Math.random() - 0.5) * 2 * dpr;
          dy = (Math.random() - 0.5) * 2 * dpr;
          d2 = 25 * dpr * dpr;
        }
        if (d2 > 40000 * dpr * dpr) continue;
        let f = (repulseK / d2) * a;
        if (f > 4 * dpr) f = 4 * dpr;
        const d = Math.sqrt(d2);
        const fx = (dx / d) * f;
        const fy = (dy / d) * f;
        p.vx -= fx;
        p.vy -= fy;
        q.vx += fx;
        q.vy += fy;
      }
    }

    // Muelles: juntan enlazados, separan lejanos.
    for (const [p, q] of this.edges) {
      const dx = q.x - p.x;
      const dy = q.y - p.y;
      const d = Math.hypot(dx, dy) || 1;
      const f = (d - rest) * 0.05 * this.alpha;
      p.vx += (dx / d) * f;
      p.vy += (dy / d) * f;
      q.vx -= (dx / d) * f;
      q.vy -= (dy / d) * f;
    }

    // Gravedad hacia el centro + integración amortiguada.
    const maxSpeed = 12 * dpr;
    for (const nd of nodes) {
      nd.vx += (w / 2 - nd.x) * 0.0015 * this.alpha;
      nd.vy += (h / 2 - nd.y) * 0.0015 * this.alpha;
      if (this.drag === nd) {
        nd.vx = 0;
        nd.vy = 0;
        continue;
      }
      nd.vx *= 0.7;
      nd.vy *= 0.7;
      nd.x += Math.max(-maxSpeed, Math.min(maxSpeed, nd.vx));
      nd.y += Math.max(-maxSpeed, Math.min(maxSpeed, nd.vy));
    }
  }

  private draw() {
    const ctx = this.ctx;
    const { width: w, height: h } = this.canvas;
    const dpr = devicePixelRatio;
    ctx.clearRect(0, 0, w, h);

    ctx.strokeStyle = "rgba(140,140,170,0.35)";
    ctx.lineWidth = 1.2 * dpr;
    ctx.beginPath();
    for (const [a, b] of this.edges) {
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
    }
    ctx.stroke();

    const showAllLabels = this.nodes.length < 250;
    for (const nd of this.nodes) {
      const r = (4 + Math.min(8, nd.degree * 1.2)) * dpr;
      const isHover = nd === this.hover;
      ctx.beginPath();
      ctx.arc(nd.x, nd.y, r, 0, Math.PI * 2);
      ctx.fillStyle = isHover
        ? "#e2d8ff"
        : nd.degree > 3
          ? "#a78bfa"
          : nd.degree > 0
            ? "#8b7ce0"
            : "#6b5fb8";
      ctx.fill();
      if (isHover || showAllLabels || nd.degree > 2) {
        ctx.fillStyle = "#cfcae0";
        ctx.font = `${11 * dpr}px "Segoe UI", sans-serif`;
        ctx.textAlign = "center";
        ctx.fillText(nd.label, nd.x, nd.y + r + 12 * dpr);
      }
    }
  }

  private pick(px: number, py: number): GNode | null {
    const dpr = devicePixelRatio;
    let best: GNode | null = null;
    let bestD = Infinity;
    for (const nd of this.nodes) {
      const d = Math.hypot(nd.x - px, nd.y - py);
      if (d < 16 * dpr && d < bestD) {
        best = nd;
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
    if (this.drag) this.canvas.setPointerCapture(e.pointerId);
  }

  private onMove(e: PointerEvent) {
    if (!this.drag) return;
    const [x, y] = this.evtPos(e);
    this.drag.x = x;
    this.drag.y = y;
    this.dragged = true;
    if (!this.running) this.draw(); // sim asentada: redibujo estático
  }

  private onUp() {
    if (this.drag) {
      if (!this.dragged) this.onOpen(this.drag.id);
      this.drag = null;
    }
  }

  private onHover(e: MouseEvent) {
    const [x, y] = this.evtPos(e);
    const prev = this.hover;
    this.hover = this.pick(x, y);
    if (this.hover !== prev) {
      this.canvas.style.cursor = this.hover ? "pointer" : "default";
      if (!this.running) this.draw();
    }
  }
}
