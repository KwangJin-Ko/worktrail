// Folding in the editor: a heading hides everything below it up to the next heading of its level
// (or a higher one), a code block shrinks to its first lines. Only how the document is shown:
// the stored Markdown never changes. What is folded is remembered per document (localStorage).
import { isKorean, tr } from '../i18n';
import { Plugin, PluginKey, type EditorState } from '@milkdown/kit/prose/state';
import { Decoration, DecorationSet } from '@milkdown/kit/prose/view';
import type { Node as ProseNode } from '@milkdown/kit/prose/model';

// The editor's own words (the shared "접기"/"펼치기" keys read "Collapse"/"Expand", which is for panels).
const FOLD = isKorean ? '접기' : 'Fold';
const UNFOLD = isKorean ? '펼치기' : 'Unfold';

export const foldKey = new PluginKey<number[]>('ws-fold');

interface Section {
  /** Position of the heading. */
  pos: number;
  /** Top-level nodes hidden when it is folded: [from, to) positions of each. */
  hidden: [number, number][];
}

/** Top-level headings with what lies below each. */
export function sections(doc: ProseNode): Section[] {
  const tops: { node: ProseNode; pos: number }[] = [];
  doc.forEach((node, pos) => tops.push({ node, pos }));
  const out: Section[] = [];
  tops.forEach((t, i) => {
    if (t.node.type.name !== 'heading') return;
    const level = Number(t.node.attrs.level ?? 1);
    const hidden: [number, number][] = [];
    for (let j = i + 1; j < tops.length; j++) {
      const n = tops[j];
      if (n.node.type.name === 'heading' && Number(n.node.attrs.level ?? 1) <= level) break;
      hidden.push([n.pos, n.pos + n.node.nodeSize]);
    }
    if (hidden.length > 0) out.push({ pos: t.pos, hidden });
  });
  return out;
}

function codeBlocks(doc: ProseNode): { pos: number; node: ProseNode }[] {
  const out: { pos: number; node: ProseNode }[] = [];
  doc.descendants((node, pos) => {
    if (node.type.name === 'code_block') out.push({ pos, node });
    return node.type.name !== 'code_block' && !node.isTextblock;
  });
  return out;
}

/** Names that survive a reload: a heading by its level and text, a code block by its place. */
function namesOf(doc: ProseNode, folded: number[]): string[] {
  const out: string[] = [];
  const blocks = codeBlocks(doc);
  for (const pos of folded) {
    const node = doc.nodeAt(pos);
    if (node?.type.name === 'heading') out.push(`h:${node.attrs.level}:${node.textContent.trim()}`);
    else if (node?.type.name === 'code_block') out.push(`c:${blocks.findIndex((b) => b.pos === pos)}`);
  }
  return out;
}
function positionsOf(doc: ProseNode, names: string[]): number[] {
  const want = new Set(names);
  const out: number[] = [];
  doc.forEach((node, pos) => {
    if (node.type.name === 'heading' && want.has(`h:${node.attrs.level}:${node.textContent.trim()}`)) out.push(pos);
  });
  codeBlocks(doc).forEach((b, i) => want.has(`c:${i}`) && out.push(b.pos));
  return out;
}

const storeName = (key: string): string => `worktrail.fold.${key}`;
function load(key: string | undefined): string[] {
  if (!key) return [];
  try {
    const v: unknown = JSON.parse(localStorage.getItem(storeName(key)) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}
function save(key: string | undefined, names: string[]): void {
  if (!key) return;
  try {
    if (names.length) localStorage.setItem(storeName(key), JSON.stringify(names));
    else localStorage.removeItem(storeName(key));
  } catch {
    // remembering is optional
  }
}

const foldable = (doc: ProseNode, pos: number): boolean => {
  const name = pos >= 0 && pos < doc.content.size ? doc.nodeAt(pos)?.type.name : undefined;
  return name === 'heading' || name === 'code_block';
};

export function isFolded(state: EditorState, pos: number): boolean {
  return (foldKey.getState(state) ?? []).includes(pos);
}

/** Lines of a folded code block that stay in sight. A block no longer than this has nothing to fold. */
export const CODE_PREVIEW_LINES = 3;

export function foldPlugin(storageKey?: string): Plugin<number[]> {
  // Below a code block: the same switch as the one at its top, so a long block folds from its end
  // too, and a folded one says how much it hides.
  const foot = (pos: number, folded: boolean, lines: number) => (): HTMLElement => {
    const wrap = document.createElement('div');
    wrap.className = `ws-fold-foot${folded ? ' on' : ''}`;
    wrap.contentEditable = 'false';
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'ws-fold-end';
    b.tabIndex = -1;
    b.textContent = folded ? tr('펼치기 · 전체 {n}줄', { n: lines }) : FOLD;
    b.setAttribute('aria-expanded', String(!folded));
    b.dataset.foldPos = String(pos);
    wrap.append(b);
    return wrap;
  };
  const button = (pos: number, folded: boolean, kind: 'heading' | 'code') => (): HTMLElement => {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = `ws-fold ws-fold-${kind}${folded ? ' on' : ''}`;
    b.contentEditable = 'false';
    b.tabIndex = -1;
    b.title = folded ? UNFOLD : FOLD;
    b.setAttribute('aria-label', b.title);
    b.setAttribute('aria-expanded', String(!folded));
    b.dataset.foldPos = String(pos);
    // The mark is drawn by the style sheet, so the heading's own text stays what was typed.
    return b;
  };
  return new Plugin<number[]>({
    key: foldKey,
    state: {
      init: (_config, state) => positionsOf(state.doc, load(storageKey)),
      apply(tx, value, _old, state) {
        let folded = value;
        if (tx.docChanged) folded = folded.map((p) => tx.mapping.map(p, 1)).filter((p) => foldable(tx.doc, p));
        const toggle = tx.getMeta(foldKey) as number | undefined;
        if (typeof toggle === 'number' && foldable(tx.doc, toggle)) {
          folded = folded.includes(toggle) ? folded.filter((p) => p !== toggle) : [...folded, toggle];
        }
        // Typing must never go on out of sight: a fold opens when the caret ends up inside it.
        if ((tx.docChanged || tx.selectionSet) && folded.length > 0) {
          const at = state.selection.from;
          const hiding = sections(tx.doc).filter((s) => folded.includes(s.pos) && s.hidden.some(([a, b]) => at > a && at < b));
          if (hiding.length > 0) folded = folded.filter((p) => !hiding.some((s) => s.pos === p));
        }
        if (folded !== value) save(storageKey, namesOf(tx.doc, folded));
        return folded;
      },
    },
    props: {
      decorations(state) {
        const folded = foldKey.getState(state) ?? [];
        const doc = state.doc;
        const decos: Decoration[] = [];
        for (const s of sections(doc)) {
          const on = folded.includes(s.pos);
          decos.push(Decoration.widget(s.pos + 1, button(s.pos, on, 'heading'), { side: -1, ignoreSelection: true, key: `fh:${s.pos}:${on}` }));
          if (!on) continue;
          const node = doc.nodeAt(s.pos)!;
          decos.push(Decoration.node(s.pos, s.pos + node.nodeSize, { class: 'ws-folded' }));
          for (const [a, b] of s.hidden) decos.push(Decoration.node(a, b, { class: 'ws-fold-hidden' }));
        }
        for (const b of codeBlocks(doc)) {
          const lines = b.node.textContent.split('\n').length;
          if (lines <= CODE_PREVIEW_LINES) continue;
          const on = folded.includes(b.pos);
          const end = b.pos + b.node.nodeSize;
          decos.push(Decoration.widget(b.pos + 1, button(b.pos, on, 'code'), { side: -1, ignoreSelection: true, key: `fc:${b.pos}:${on}` }));
          decos.push(Decoration.widget(end, foot(b.pos, on, lines), { side: -1, ignoreSelection: true, key: `ff:${b.pos}:${on}:${lines}` }));
          if (on) decos.push(Decoration.node(b.pos, end, { class: 'ws-code-folded' }));
        }
        return DecorationSet.create(doc, decos);
      },
      handleDOMEvents: {
        mousedown(view, event) {
          const target = event.target as Element | null;
          const b = target?.closest?.<HTMLElement>('button.ws-fold, button.ws-fold-end');
          if (b && view.dom.contains(b)) {
            event.preventDefault();
            view.dispatch(view.state.tr.setMeta(foldKey, Number(b.dataset.foldPos)));
            return true;
          }
          // A folded code block opens wherever it is pressed.
          const pre = target?.closest?.<HTMLElement>('pre.ws-code-folded');
          if (!pre || !view.dom.contains(pre)) return false;
          const pos = view.posAtDOM(pre, 0) - 1;
          if (!isFolded(view.state, pos)) return false;
          view.dispatch(view.state.tr.setMeta(foldKey, pos));
          return false;
        },
      },
    },
  });
}
