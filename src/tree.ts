import { state } from "./state";
import { icons } from "./icons";

interface TreeNode {
  name: string;
  path: string;
  isDir: boolean;
  isMd: boolean;
  children: TreeNode[];
}

export interface TreeHooks {
  openFile: (path: string) => void;
  getActive: () => string | null;
}

const expanded = new Set<string>();

function buildTree(): TreeNode {
  const root: TreeNode = { name: "", path: "", isDir: true, isMd: false, children: [] };
  const map = new Map<string, TreeNode>([["", root]]);
  const files = [...(state.index?.files ?? [])].sort((a, b) =>
    a.path.localeCompare(b.path)
  );
  for (const f of files) {
    const parts = f.path.split("/");
    let cur = root;
    let acc = "";
    for (let i = 0; i < parts.length; i++) {
      acc = acc ? `${acc}/${parts[i]}` : parts[i];
      const isLeaf = i === parts.length - 1;
      let node = map.get(acc);
      if (!node) {
        node = {
          name: parts[i],
          path: acc,
          isDir: !isLeaf,
          isMd: isLeaf && f.isMd,
          children: [],
        };
        map.set(acc, node);
        cur.children.push(node);
      }
      cur = node;
    }
  }
  const sortRec = (n: TreeNode) => {
    n.children.sort((a, b) =>
      a.isDir !== b.isDir ? (a.isDir ? -1 : 1) : a.name.localeCompare(b.name)
    );
    n.children.forEach(sortRec);
  };
  sortRec(root);
  return root;
}

export function renderTree(hooks: TreeHooks) {
  const el = document.getElementById("filetree");
  if (!el) return;
  el.innerHTML = "";
  if (!state.index) return;

  const root = buildTree();
  const active = hooks.getActive();

  const renderNode = (node: TreeNode, depth: number, container: HTMLElement) => {
    const row = document.createElement("div");
    row.className = "row" + (!node.isDir && node.path === active ? " active" : "");
    row.style.paddingLeft = `${8 + depth * 14}px`;

    if (node.isDir) {
      const open = expanded.has(node.path);
      row.classList.toggle("open", open);
      row.innerHTML = `${icons.chevron}${icons.folder}<span>${node.name}</span>`;
      row.addEventListener("click", () => {
        if (expanded.has(node.path)) expanded.delete(node.path);
        else expanded.add(node.path);
        renderTree(hooks);
      });
      container.appendChild(row);
      if (open) {
        const childBox = document.createElement("div");
        container.appendChild(childBox);
        node.children.forEach((c) => renderNode(c, depth + 1, childBox));
      }
    } else {
      row.innerHTML = `<span style="width:10px;flex:none"></span>${icons.file}<span>${node.name}</span>`;
      row.title = node.path;
      row.addEventListener("click", () => hooks.openFile(node.path));
      container.appendChild(row);
    }
  };

  root.children.forEach((c) => renderNode(c, 0, el));
}
