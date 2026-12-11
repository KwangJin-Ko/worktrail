// A heading line can become a document of its own: while the caret is in a heading, a small
// button at its end makes a document below this one, named after the heading, and turns the
// heading's text into the link to it ([[title]]).
import { tr } from '../i18n';
import { Plugin, PluginKey, type EditorState } from '@milkdown/kit/prose/state';
import { Decoration, DecorationSet, type EditorView } from '@milkdown/kit/prose/view';
import type { Node as ProseNode } from '@milkdown/kit/prose/model';

/** The heading's text as a document title: without what a [[link]] cannot hold. */
export const subpageTitle = (text: string): string => text.replace(/[[\]|\n]/g, ' ').replace(/\s+/g, ' ').trim();

/** The heading the caret is in, when a document can be made of it: it has text and is not a link already. */
export function headingForSubpage(state: EditorState): { pos: number; node: ProseNode; title: string } | null {
  const { $from, $to } = state.selection;
  if (!$from.sameParent($to) || $from.parent.type.name !== 'heading') return null;
  const node = $from.parent;
  const title = subpageTitle(node.textContent);
  if (!title) return null;
  let linked = false;
  node.forEach((child) => (linked ||= child.type.name === 'wikilink'));
  if (linked) return null;
  return { pos: $from.before(), node, title };
}

/** Where the heading with this text is now: at `pos` if it still is, else the first one with the text. */
function findHeading(doc: ProseNode, pos: number, text: string): number | null {
  const at = pos >= 0 && pos < doc.content.size ? doc.nodeAt(pos) : null;
  if (at?.type.name === 'heading' && at.textContent === text) return pos;
  let found: number | null = null;
  doc.descendants((node, p) => {
    if (found === null && node.type.name === 'heading' && node.textContent === text) found = p;
    return found === null && !node.isTextblock;
  });
  return found;
}

/**
 * `make` creates the document (or finds that one of this title exists) and says whether the
 * heading may point at it; `link` builds the link node for a title.
 */
export function subpagePlugin(make: (title: string) => Promise<boolean>, link: (title: string) => ProseNode): Plugin {
  let busy = false;
  const run = (view: EditorView): void => {
    const h = headingForSubpage(view.state);
    if (!h || busy) return;
    const text = h.node.textContent;
    busy = true;
    void make(h.title)
      .then((ok) => {
        if (!ok || view.isDestroyed) return;
        const pos = findHeading(view.state.doc, h.pos, text);
        if (pos === null) return;
        const node = view.state.doc.nodeAt(pos)!;
        view.dispatch(view.state.tr.replaceWith(pos + 1, pos + node.nodeSize - 1, link(h.title)).scrollIntoView());
      })
      .finally(() => {
        busy = false;
      });
  };
  const button = (): HTMLElement => {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'ws-subpage';
    b.contentEditable = 'false';
    b.tabIndex = -1;
    b.textContent = tr('하위 문서로 만들기');
    b.title = tr('이 제목으로 하위 문서를 만들고, 이 줄을 그 문서로 가는 링크로 바꿉니다');
    return b;
  };
  return new Plugin({
    key: new PluginKey('ws-subpage'),
    props: {
      decorations(state) {
        const h = headingForSubpage(state);
        if (!h) return null;
        return DecorationSet.create(state.doc, [Decoration.widget(h.pos + h.node.nodeSize - 1, button, { side: 1, ignoreSelection: true, key: 'subpage' })]);
      },
      handleDOMEvents: {
        mousedown(view, event) {
          const b = (event.target as Element | null)?.closest?.('button.ws-subpage');
          if (!b || !view.dom.contains(b)) return false;
          event.preventDefault();
          run(view);
          return true;
        },
      },
    },
  });
}
