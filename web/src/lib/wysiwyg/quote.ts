// Quotes of several kinds in the editor: plain, notice, caution, warning, and a message from
// Slack or a mail (for text pasted from there). The kind is an attribute
// of the quote; in Markdown it is the first line "[!NOTE]" (see lib/quote-kinds.ts). While the
// caret is in a quote, a small row of buttons at its top right changes the kind.
import { isKorean } from '../i18n';
import { blockquoteSchema } from '@milkdown/kit/preset/commonmark';
import { Plugin, PluginKey, type EditorState } from '@milkdown/kit/prose/state';
import { Decoration, DecorationSet, type EditorView } from '@milkdown/kit/prose/view';
import { $prose, $remark } from '@milkdown/kit/utils';
import { QUOTE_KINDS, QUOTE_MARKER, quoteKind, splitQuoteMarker, type QuoteKind } from '../quote-kinds';

// One word each, read as a name of the kind (not the shared "일반"/"경고" of other screens).
export const QUOTE_LABEL: Record<QuoteKind | '', string> = isKorean
  ? { '': '일반', note: '노티', caution: '주의', warning: '경고', slack: '슬랙', mail: '메일' }
  : { '': 'Plain', note: 'Note', caution: 'Caution', warning: 'Warning', slack: 'Slack', mail: 'Mail' };

interface MdNode {
  type: string;
  value?: string;
  children?: MdNode[];
}

/** The kind a parsed quote names in its first line, and its children without that line. */
export function splitAlert(quote: MdNode): { kind: QuoteKind | ''; children: MdNode[] } {
  const children = quote.children ?? [];
  const para = children[0];
  const first = para?.type === 'paragraph' ? para.children?.[0] : undefined;
  const found = first?.type === 'text' ? splitQuoteMarker(first.value ?? '') : null;
  if (!para || !first || !found) return { kind: '', children };
  const inline = found.rest ? [{ ...first, value: found.rest }, ...para.children!.slice(1)] : para.children!.slice(1);
  // A line break right after the marker belongs to the marker.
  if (!found.rest && inline[0]?.type === 'break') inline.shift();
  const rest = children.slice(1);
  return { kind: found.kind, children: inline.length > 0 ? [{ ...para, children: inline }, ...rest] : rest };
}

// Written back as its own first line, with no blank line after it.
const alertToMarkdown = {
  handlers: { alertMarker: (node: { value: string }) => `[!${node.value}]` },
  join: [(left: { type: string }) => (left.type === 'alertMarker' ? 0 : undefined)],
};
const remarkAlert = $remark('remarkQuoteKind', () =>
  function (this: { data(): Record<string, unknown[] | undefined> }) {
    (this.data().toMarkdownExtensions ??= []).push(alertToMarkdown);
  } as never,
);

const kindQuote = blockquoteSchema.extendSchema((prev) => (ctx) => {
  const base = prev(ctx);
  return {
    ...base,
    attrs: { ...base.attrs, kind: { default: '' } },
    parseDOM: [{ tag: 'blockquote', getAttrs: (dom) => ({ kind: quoteKind((dom as HTMLElement).dataset.kind) }) }],
    toDOM: (node) => ['blockquote', node.attrs.kind ? { 'data-kind': String(node.attrs.kind) } : {}, 0],
    parseMarkdown: {
      match: base.parseMarkdown.match,
      runner: (state, node, type) => {
        const { kind, children } = splitAlert(node as unknown as MdNode);
        state.openNode(type, { kind }).next(children as never).closeNode();
      },
    },
    toMarkdown: {
      match: base.toMarkdown.match,
      runner: (state, node) => {
        const kind = quoteKind(node.attrs.kind);
        state.openNode('blockquote');
        if (kind) state.addNode('alertMarker', undefined, QUOTE_MARKER[kind]);
        state.next(node.content).closeNode();
      },
    },
  };
});

/** The innermost quote the caret is in. */
export function quoteAtSelection(state: EditorState): { pos: number; kind: QuoteKind | '' } | null {
  const { $from } = state.selection;
  for (let d = $from.depth; d > 0; d--) {
    const node = $from.node(d);
    if (node.type.name === 'blockquote') return { pos: $from.before(d), kind: quoteKind(node.attrs.kind) };
  }
  return null;
}

/** Gives the quote the caret is in a kind ('' = plain). */
export function setQuoteKind(view: EditorView, kind: QuoteKind | ''): boolean {
  const q = quoteAtSelection(view.state);
  if (!q) return false;
  const node = view.state.doc.nodeAt(q.pos)!;
  view.dispatch(view.state.tr.setNodeMarkup(q.pos, undefined, { ...node.attrs, kind }));
  return true;
}

const kindSwitch = $prose(() => {
  const row = (current: QuoteKind | '') => (): HTMLElement => {
    const wrap = document.createElement('span');
    wrap.className = 'ws-quote-kinds';
    wrap.contentEditable = 'false';
    for (const k of ['', ...QUOTE_KINDS] as const) {
      const b = document.createElement('button');
      b.type = 'button';
      b.tabIndex = -1;
      b.className = `ws-quote-kind${k === current ? ' on' : ''}`;
      b.dataset.kind = k;
      b.setAttribute('aria-pressed', String(k === current));
      b.textContent = QUOTE_LABEL[k];
      wrap.append(b);
    }
    return wrap;
  };
  return new Plugin({
    key: new PluginKey('ws-quote-kind'),
    props: {
      decorations(state) {
        const q = quoteAtSelection(state);
        if (!q) return null;
        return DecorationSet.create(state.doc, [Decoration.widget(q.pos + 1, row(q.kind), { side: -1, ignoreSelection: true, key: `qk:${q.kind}` })]);
      },
      handleDOMEvents: {
        mousedown(view, event) {
          const b = (event.target as Element | null)?.closest?.<HTMLElement>('button.ws-quote-kind');
          if (!b || !view.dom.contains(b)) return false;
          event.preventDefault();
          setQuoteKind(view, quoteKind(b.dataset.kind));
          return true;
        },
      },
    },
  });
});

export const quoteKinds = [remarkAlert, kindQuote, kindSwitch].flat();
