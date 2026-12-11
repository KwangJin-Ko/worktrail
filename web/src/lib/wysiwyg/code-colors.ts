// Code blocks in the editor: the words are colored by the block's language, and a small list at
// the block's top right chooses that language (the name after the opening fence in Markdown).
import { isKorean } from '../i18n';
import { Plugin, PluginKey } from '@milkdown/kit/prose/state';
import { Decoration, DecorationSet, type EditorView } from '@milkdown/kit/prose/view';
import type { Node as ProseNode } from '@milkdown/kit/prose/model';
import { CODE_LANGS, codeLang, highlightRanges, type CodeRange } from '../code-highlight';

const NONE = isKorean ? '색 없음' : 'No colors';
const LABEL = isKorean ? '코드 언어' : 'Language of the code';

// A block that did not change keeps its node, so its colors are worked out once.
const cache = new WeakMap<ProseNode, CodeRange[]>();
function rangesOf(node: ProseNode): CodeRange[] {
  let r = cache.get(node);
  if (!r) cache.set(node, (r = highlightRanges(node.textContent, node.attrs.language)));
  return r;
}

export function codeColorsPlugin(): Plugin {
  const picker = (language: string) => (view: EditorView, getPos: () => number | undefined): HTMLElement => {
    const select = document.createElement('select');
    select.className = 'ws-code-lang';
    select.contentEditable = 'false';
    select.tabIndex = -1;
    select.setAttribute('aria-label', LABEL);
    select.title = LABEL;
    const known = codeLang(language);
    const options: [string, string][] = [['', NONE], ...CODE_LANGS.map((l): [string, string] => [l.id, l.label])];
    // A language written by hand that has no colors here stays what it is until another is chosen.
    if (language && !known) options.push([language, language]);
    for (const [value, label] of options) {
      const o = document.createElement('option');
      o.value = value;
      o.textContent = label;
      select.append(o);
    }
    select.value = known || language;
    select.addEventListener('change', () => {
      const pos = getPos();
      if (pos === undefined) return;
      // The widget sits just inside the block.
      const at = pos - 1;
      const node = view.state.doc.nodeAt(at);
      if (node?.type.name !== 'code_block') return;
      view.dispatch(view.state.tr.setNodeMarkup(at, undefined, { ...node.attrs, language: select.value }));
      view.focus();
    });
    return select;
  };
  return new Plugin({
    key: new PluginKey('ws-code-colors'),
    props: {
      decorations(state) {
        const decos: Decoration[] = [];
        state.doc.descendants((node, pos) => {
          if (node.type.name !== 'code_block') return !node.isTextblock;
          const language = String(node.attrs.language ?? '');
          decos.push(
            Decoration.widget(pos + 1, picker(language), {
              side: -1,
              ignoreSelection: true,
              key: `cl:${language}`,
              stopEvent: () => true,
            }),
          );
          for (const r of rangesOf(node)) decos.push(Decoration.inline(pos + 1 + r.from, pos + 1 + r.to, { class: r.cls }));
          return false;
        });
        return decos.length ? DecorationSet.create(state.doc, decos) : null;
      },
    },
  });
}
