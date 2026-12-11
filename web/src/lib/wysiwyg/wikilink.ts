// [[위키 링크]] for the WYSIWYG editor: a micromark construct so the Markdown parser knows the syntax
// (and backslash escapes keep working), an mdast node that is written back verbatim (a plain text
// node would get its brackets escaped by the serializer), and the ProseMirror node shown as a link.
import { InputRule } from '@milkdown/kit/prose/inputrules';
import { $inputRule, $nodeSchema, $remark } from '@milkdown/kit/utils';
import { wikiHref, wikiParts } from '../heading-links';

/** Target and label of the text between [[ and ]], as lib/markdown.ts reads it. */
export function parseWiki(raw: string): { target: string; label: string } {
  const bar = raw.indexOf('|');
  const target = (bar >= 0 ? raw.slice(0, bar) : raw).trim();
  const label = (bar >= 0 ? raw.slice(bar + 1) : raw).trim() || target;
  return { target, label };
}
export { wikiHref };

// ---- micromark syntax: [[ ... ]] on one line, no brackets inside, a non-blank target ----
// Character codes: 91 '[', 93 ']', 124 '|'. Line endings are negative codes below -2; null is the end.
type Code = number | null;
type State = (code: Code) => State | undefined;
interface Effects {
  enter(type: string): unknown;
  exit(type: string): unknown;
  consume(code: Code): void;
}

function tokenizeWiki(effects: Effects, ok: State, nok: State): State {
  let hasTarget = false;
  let inLabel = false;

  const start: State = (code) => {
    if (code !== 91) return nok(code);
    effects.enter('wikiLink');
    effects.enter('wikiLinkMarker');
    effects.consume(code);
    return open;
  };
  const open: State = (code) => {
    if (code !== 91) return nok(code);
    effects.consume(code);
    effects.exit('wikiLinkMarker');
    effects.enter('wikiLinkData');
    return inside;
  };
  const inside: State = (code) => {
    if (code === null || code < -2 || code === 91) return nok(code);
    if (code === 93) {
      if (!hasTarget) return nok(code);
      effects.exit('wikiLinkData');
      effects.enter('wikiLinkMarker');
      effects.consume(code);
      return close;
    }
    if (code === 124) inLabel = true;
    else if (!inLabel && code !== 32 && code > 0) hasTarget = true;
    effects.consume(code);
    return inside;
  };
  const close: State = (code) => {
    if (code !== 93) return nok(code);
    effects.consume(code);
    effects.exit('wikiLinkMarker');
    effects.exit('wikiLink');
    return ok;
  };
  return start;
}

const wikiSyntax = { text: { 91: { name: 'wikiLink', tokenize: tokenizeWiki } } };

interface CompileContext {
  enter(node: unknown, token: unknown): void;
  exit(token: unknown): void;
  sliceSerialize(token: unknown): string;
  stack: { value?: string }[];
}
const wikiFromMarkdown = {
  enter: {
    wikiLink(this: CompileContext, token: unknown) {
      this.enter({ type: 'wikiLink', value: '' }, token);
    },
  },
  exit: {
    wikiLinkData(this: CompileContext, token: unknown) {
      this.stack[this.stack.length - 1].value = this.sliceSerialize(token);
    },
    wikiLink(this: CompileContext, token: unknown) {
      this.exit(token);
    },
  },
};
const wikiToMarkdown = {
  handlers: { wikiLink: (node: { value: string }) => `[[${node.value}]]` },
};

/** Teaches remark (parse and stringify) the wiki link. */
export const remarkWikiLink = $remark('remarkWikiLink', () =>
  function (this: { data(): Record<string, unknown[] | undefined> }) {
    const data = this.data();
    (data.micromarkExtensions ??= []).push(wikiSyntax);
    (data.fromMarkdownExtensions ??= []).push(wikiFromMarkdown);
    (data.toMarkdownExtensions ??= []).push(wikiToMarkdown);
  } as never,
);

/** The link as one unit in the document. `raw` is the exact text between the brackets. */
export const wikiLinkSchema = $nodeSchema('wikilink', () => ({
  inline: true,
  group: 'inline',
  atom: true,
  selectable: true,
  draggable: false,
  attrs: { raw: { default: '', validate: 'string' } },
  parseDOM: [
    {
      tag: 'a.wikilink[data-raw]',
      priority: 60,
      getAttrs: (dom) => ({ raw: (dom as HTMLElement).dataset.raw ?? '' }),
    },
  ],
  toDOM: (node) => {
    const { target, label } = parseWiki(node.attrs.raw as string);
    // The label is set as a text node by ProseMirror, so stored text can never become markup.
    const { title, heading } = wikiParts(target);
    return [
      'a',
      { class: 'wikilink', href: wikiHref(target), 'data-wiki': title, 'data-heading': heading, 'data-raw': node.attrs.raw },
      // "문서#제목" reads better as "문서 › 제목" (and "#제목" as the heading alone) unless a label was given.
      label === target && heading ? (title ? `${title} › ${heading}` : heading) : label,
    ];
  },
  leafText: (node) => `[[${node.attrs.raw}]]`,
  parseMarkdown: {
    match: (node) => node.type === 'wikiLink',
    runner: (state, node, type) => {
      state.addNode(type, { raw: String(node.value ?? '') });
    },
  },
  toMarkdown: {
    match: (node) => node.type.name === 'wikilink',
    runner: (state, node) => {
      state.addNode('wikiLink', undefined, node.attrs.raw as string);
    },
  },
}));

/** Typing the closing ]] turns [[제목]] into the link. */
export const wikiLinkInputRule = $inputRule(
  (ctx) =>
    new InputRule(/\[\[([^[\]\n]+)\]\]$/, (state, match, start, end) => {
      const raw = match[1];
      if (!parseWiki(raw).target) return null;
      const $start = state.doc.resolve(start);
      if ($start.parent.type.spec.code) return null;
      return state.tr.replaceWith(start, end, wikiLinkSchema.type(ctx).create({ raw }));
    }),
);

export const wikiLink = [remarkWikiLink, wikiLinkSchema, wikiLinkInputRule].flat();
