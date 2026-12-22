// The WYSIWYG Markdown editor (Milkdown: ProseMirror + remark). Framework-free so it can be unit-tested.
// Only reached through a dynamic import, so none of this is in the first-screen bundle.
//
// The stored format stays Markdown. Source preservation (preserveSourceCtx) is the round-trip guard:
// an unedited document serializes to the exact text it was loaded from, and after an edit only the
// top-level blocks that changed are written anew.
import { tr } from '../i18n';
import {
  Editor, commandsCtx, defaultValueCtx, documentSerializerCtx, editorViewCtx, editorViewOptionsCtx,
  markdownSourceKey, parserCtx, preserveSourceCtx, remarkStringifyOptionsCtx, rootCtx,
} from '@milkdown/kit/core';
import type { Ctx } from '@milkdown/kit/ctx';
import {
  codeBlockSchema, commonmark, createCodeBlockCommand, imageSchema, linkSchema, insertHrCommand, listItemSchema, bulletListSchema, paragraphSchema,
  remarkPreserveEmptyLinePlugin, syncHeadingIdPlugin, wrapInBlockquoteCommand, wrapInBulletListCommand, wrapInHeadingCommand,
  wrapInOrderedListCommand,
} from '@milkdown/kit/preset/commonmark';
import { addRowAfterCommand, gfm, insertTableCommand, remarkGFMPlugin, tableEditingPlugin, taskCheckboxPlugin } from '@milkdown/kit/preset/gfm';
import { clipboard } from '@milkdown/kit/plugin/clipboard';
import { gapCursorPlugin } from '@milkdown/kit/plugin/cursor';
import { history } from '@milkdown/kit/plugin/history';
import { InputRule } from '@milkdown/kit/prose/inputrules';
import { DOMParser, DOMSerializer, type Node as ProseNode } from '@milkdown/kit/prose/model';
import { Plugin, PluginKey, Selection, TextSelection } from '@milkdown/kit/prose/state';
import { goToNextCell, isInTable } from '@milkdown/kit/prose/tables';
import { findWrapping } from '@milkdown/kit/prose/transform';
import { Decoration, DecorationSet, type EditorView } from '@milkdown/kit/prose/view';
import { $inputRule, $prose, replaceAll } from '@milkdown/kit/utils';
import { parseWiki, wikiLink, wikiLinkSchema } from './wikilink';
import { subpagePlugin } from './subpage';
import { quoteKinds, setQuoteKind } from './quote';
import { codeColorsPlugin } from './code-colors';
import { tableSizes } from './table-size';
import { quoteKind } from '../quote-kinds';
import { markdownOfPaste } from './paste-markdown';
import { caretAfterReplace } from '../doc-sync';
import { createSuggest, type LinkSource } from './suggest';
import { isRecordCode, scrollToHeading, wikiParts } from '../heading-links';
import { fileInfo, linkDecor, shortLinkText } from '../file-links';
import { foldPlugin } from './fold';
import { imageResizePlugin } from './image-resize';
import { tableMenuPlugin } from './table-menu';
import { arrowInputRules } from './arrows';
import { imageWidth, joinImageAlt, splitImageAlt } from '../image-size';

/**
 * Pasted text that is written as Markdown is read as Markdown, also when the clipboard has an HTML
 * version without any structure of its own (the clipboard plugin after this one would take that
 * HTML, one paragraph per line). Ctrl+Shift+V still pastes the text as it is.
 */
const markdownPaste = $prose(
  (ctx) =>
    new Plugin({
      key: new PluginKey('ws-markdown-paste'),
      props: {
        handlePaste(view, event) {
          const data = event.clipboardData;
          if (!data || view.props.editable?.(view.state) === false) return false;
          if (view.state.selection.$from.parent.type.spec.code) return false;
          const html = data.getData('text/html');
          // Without HTML the clipboard plugin parses the text as Markdown already; a copy out of a
          // code editor is its business too.
          if (!html || data.getData('vscode-editor-data')) return false;
          const markdown = markdownOfPaste(data.getData('text/plain'), html);
          if (markdown === null) return false;
          const doc = ctx.get(parserCtx)(markdown);
          if (!doc || typeof doc === 'string') return false;
          const { schema } = view.state;
          const dom = DOMSerializer.fromSchema(schema).serializeFragment(doc.content);
          view.dispatch(view.state.tr.replaceSelection(DOMParser.fromSchema(schema).parseSlice(dom)).scrollIntoView());
          return true;
        },
      },
    }),
);

export interface WysiwygOptions {
  value: string;
  placeholder?: string;
  ariaLabel?: string;
  autofocus?: boolean;
  /** Called with the Markdown of the document whenever an edit changed it. Never called for the initial load. */
  onChange: (markdown: string) => void;
  onSave?: () => void;
  onCancel?: () => void;
  /** An in-app link ([[wiki link]] or a relative path) was activated. */
  onNavigate?: (href: string) => void;
  /** Page titles that exist; wiki links to other titles are marked as missing. */
  knownTitles?: Set<string> | null;
  /** Documents and headings the "[[" list offers. Without it only the headings of this document. */
  linkSource?: LinkSource | null;
  /** Folds are remembered under this name (the document's id). */
  foldKey?: string;
  /** The owner's own icons: the list for ":", and registering a new one (null = given up). */
  icons?: { list(): Promise<{ name: string; url: string }[]>; add(): Promise<{ name: string; url: string } | null> } | null;
  /**
   * Make a document below this one with the given title (a heading's text); true when the
   * heading may become the link to it. Without it headings offer no such button.
   */
  onSubpage?: (title: string) => Promise<boolean>;
  /** Store a file and say where it is. Without it files cannot be put into the text. */
  onUpload?: (file: File) => Promise<{ url: string; name: string }>;
}

/** What to write for a stored file: a picture is shown in place, anything else is a link named after it. */
function insertStored(view: EditorView, stored: { url: string; name: string }): void {
  const { schema } = view.state;
  const info = fileInfo(stored.url);
  let tx = view.state.tr;
  if (info?.kind === 'image' && schema.nodes.image) {
    tx = tx.replaceSelectionWith(schema.nodes.image.create({ src: stored.url, alt: stored.name }));
  } else {
    const link = schema.marks.link.create({ href: stored.url });
    tx = tx.replaceSelectionWith(schema.text(stored.name, [link]), false).insertText(' ');
  }
  view.dispatch(tx.scrollIntoView());
}

export interface WysiwygHandle {
  /** Markdown of the document as it is now. */
  getMarkdown(): string;
  /** Replace the document (another version was loaded). Does not call onChange. */
  setMarkdown(markdown: string): void;
  /** Deliver a pending onChange now. */
  flush(): void;
  /** Focus the editor; with a point (client coordinates) the caret goes to the text at that place. */
  focus(at?: { x: number; y: number }): void;
  setKnownTitles(titles: Set<string> | null): void;
  destroy(): Promise<void>;
  view: EditorView;
}

/** Same rule as the read-only renderer: only same-origin paths are loaded as images. */
const LOCAL_SRC = /^\/(?!\/)/;
const SAFE_HREF = /^(https?:|mailto:|\/(?!\/)|#)/i;
const EXTERNAL = /^(https?:|mailto:)/i;

/** A serialization slower than this is debounced instead of run on every keystroke. */
const SLOW_MS = 12;
const DEBOUNCE_MS = 160;

// ---- images: never fetch a remote address chosen by stored text ----
// Done in the schema (not in a node view) because pasted Markdown is turned into DOM in the live
// document on its way in, and an <img> element starts loading as soon as it has a src.
const safeImage = imageSchema.extendSchema((prev) => (ctx) => {
  const base = prev(ctx);
  /** A width given in HTML is kept only for a stored picture (an outside page's sizes mean nothing here). */
  const widthOf = (src: string, value: string | null | undefined): number | null => (LOCAL_SRC.test(src) ? imageWidth(value) : null);
  return {
    ...base,
    // The width the picture is shown at, written into the Markdown as ![name|width](…).
    attrs: { ...base.attrs, width: { default: null } },
    parseDOM: [
      {
        tag: 'img[src]',
        getAttrs: (dom) => {
          const el = dom as HTMLElement;
          const src = el.getAttribute('src') ?? '';
          return { src, alt: el.getAttribute('alt') ?? '', title: el.getAttribute('title') ?? '', width: widthOf(src, el.getAttribute('width')) };
        },
      },
      {
        tag: 'span.img-chip[data-src]',
        getAttrs: (dom) => {
          const el = dom as HTMLElement;
          return { src: el.dataset.src ?? '', alt: el.dataset.alt ?? '', title: el.dataset.title ?? '', width: imageWidth(el.dataset.width) };
        },
      },
    ],
    toDOM: (node) => {
      const src = String(node.attrs.src ?? '');
      const alt = String(node.attrs.alt ?? '');
      const title = String(node.attrs.title ?? '');
      const width = imageWidth(node.attrs.width);
      if (LOCAL_SRC.test(src)) {
        return ['img', { src, alt, ...(title ? { title } : {}), ...(width ? { width: String(width) } : {}) }];
      }
      return [
        'span',
        {
          class: 'img-chip',
          'data-src': src,
          'data-alt': alt,
          'data-title': title,
          ...(width ? { 'data-width': String(width) } : {}),
          title: tr('{src}\n외부 이미지는 자동으로 불러오지 않습니다.', { src }),
        },
        tr('이미지: {name}', { name: alt || src }),
      ];
    },
    parseMarkdown: {
      match: base.parseMarkdown.match,
      runner: (state, node, type) => {
        const { alt, width } = splitImageAlt((node.alt as string | null) ?? '');
        state.addNode(type, { src: node.url as string, alt, title: (node.title as string | null) ?? '', width });
      },
    },
    toMarkdown: {
      match: base.toMarkdown.match,
      runner: (state, node) => {
        state.addNode('image', undefined, undefined, {
          title: node.attrs.title,
          url: node.attrs.src,
          alt: joinImageAlt(String(node.attrs.alt ?? ''), node.attrs.width),
        });
      },
    },
  };
});

// ---- links: a stored file is a chip with its type, an outside address carries its service ----
const decoratedLink = linkSchema.extendSchema((prev) => (ctx) => {
  const base = prev(ctx);
  return {
    ...base,
    toDOM: (mark) => {
      const href = String(mark.attrs.href ?? '');
      const attrs: Record<string, string> = { href: SAFE_HREF.test(href.trim()) ? href : '', ...linkDecor(href) };
      if (mark.attrs.title) attrs.title = String(mark.attrs.title);
      return ['a', attrs];
    },
  };
});

// ---- an empty paragraph (a fresh list item, a blank line being typed) ----
// The stock serializer hands remark a paragraph without a children array, which fails inside a list
// item or a quote. An empty text child writes nothing and keeps every handler working.
const emptyParagraphSafe = paragraphSchema.extendSchema((prev) => (ctx) => {
  const base = prev(ctx);
  return {
    ...base,
    toMarkdown: {
      match: base.toMarkdown.match,
      runner: (state, node) => {
        if (node.content.size > 0) return base.toMarkdown.runner(state, node);
        state.openNode('paragraph');
        state.addNode('text', undefined, '');
        state.closeNode();
      },
    },
  };
});

// ---- `[ ] ` at the start of a plain paragraph starts a task list (inside a list Milkdown's own rule runs) ----
const taskListInputRule = $inputRule(
  (ctx) =>
    new InputRule(/^\[( |x|X)?\]\s$/, (state, match, start, end) => {
      const $start = state.doc.resolve(start);
      if ($start.parent.type !== paragraphSchema.type(ctx)) return null;
      for (let d = $start.depth; d > 0; d--) if ($start.node(d).type === listItemSchema.type(ctx)) return null;
      const tx = state.tr.delete(start, end);
      const range = tx.doc.resolve(start).blockRange();
      const wrapping = range && findWrapping(range, bulletListSchema.type(ctx));
      if (!range || !wrapping) return null;
      tx.wrap(range, wrapping);
      const $pos = tx.doc.resolve(tx.mapping.map(start));
      for (let d = $pos.depth; d > 0; d--) {
        const node = $pos.node(d);
        if (node.type === listItemSchema.type(ctx)) {
          tx.setNodeMarkup($pos.before(d), undefined, { ...node.attrs, checked: /x/i.test(match[1] ?? '') });
          break;
        }
      }
      return tx;
    }),
);

export async function createWysiwyg(root: HTMLElement, options: WysiwygOptions): Promise<WysiwygHandle> {
  let lastEmitted = options.value;
  let known = options.knownTitles ?? null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let slow = false;
  let destroyed = false;
  let ctxRef: Ctx | null = null;

  const serialize = (): string => {
    const ctx = ctxRef!;
    const { state } = ctx.get(editorViewCtx);
    return ctx.get(documentSerializerCtx)(state.doc, markdownSourceKey.getState(state));
  };
  const emit = (): void => {
    clearTimeout(timer);
    timer = undefined;
    if (destroyed || !ctxRef) return;
    const t0 = performance.now();
    const markdown = serialize();
    slow = performance.now() - t0 > SLOW_MS;
    if (markdown === lastEmitted) return;
    lastEmitted = markdown;
    options.onChange(markdown);
  };
  const flush = (): void => {
    if (timer !== undefined) emit();
  };
  const open = (href: string, newTab: boolean): void => {
    if (!SAFE_HREF.test(href.trim())) return;
    flush();
    if (EXTERNAL.test(href) || newTab) window.open(href, '_blank', 'noopener,noreferrer');
    else options.onNavigate?.(href);
  };

  /** Store the files one after another and write each where the caret is. */
  async function putFiles(view: EditorView, files: File[]): Promise<void> {
    if (!options.onUpload) return;
    for (const file of files) {
      try {
        const stored = await options.onUpload(file);
        if (destroyed) return;
        insertStored(view, stored);
      } catch {
        // onUpload reports the failure itself
      }
    }
  }
  const pickFiles = (view: EditorView): void => {
    const input = document.createElement('input');
    input.type = 'file';
    input.multiple = true;
    input.onchange = () => {
      const files = [...(input.files ?? [])];
      view.focus();
      void putFiles(view, files);
    };
    input.click();
  };
  const filesPlugin = $prose(
    () =>
      new Plugin({
        key: new PluginKey('ws-files'),
        props: {
          handlePaste(view, event) {
            const files = [...(event.clipboardData?.files ?? [])];
            if (files.length > 0 && options.onUpload) {
              event.preventDefault();
              void putFiles(view, files);
              return true;
            }
            // A bare address: write it as a link with a short name instead of the whole URL.
            const text = event.clipboardData?.getData('text/plain').trim() ?? '';
            if (!/^https?:\/\/\S+$/.test(text) || view.state.selection.$from.parent.type.spec.code) return false;
            const { schema, selection } = view.state;
            const link = schema.marks.link.create({ href: text });
            if (!selection.empty) {
              view.dispatch(view.state.tr.addMark(selection.from, selection.to, link));
              return true;
            }
            const label = shortLinkText(text) ?? text;
            view.dispatch(view.state.tr.replaceSelectionWith(schema.text(label, [link]), false).scrollIntoView());
            return true;
          },
          handleDrop(view, event) {
            const files = [...(event.dataTransfer?.files ?? [])];
            if (files.length === 0 || !options.onUpload) return false;
            event.preventDefault();
            const at = view.posAtCoords({ left: event.clientX, top: event.clientY });
            if (at) view.dispatch(view.state.tr.setSelection(Selection.near(view.state.doc.resolve(at.pos))));
            void putFiles(view, files);
            return true;
          },
        },
      }),
  );

  const suggest = createSuggest({
    linkSource: options.linkSource,
    icons: options.icons,
    insertIcon(view, from, to, icon) {
      // An icon is a picture whose alt text is ":name:" (shown at the height of a line).
      const node = view.state.schema.nodes.image.create({ src: icon.url, alt: `:${icon.name}:` });
      view.dispatch(view.state.tr.replaceWith(from, to, node));
    },
    insertLink(view, from, to, raw) {
      const node = wikiLinkSchema.type(ctxRef!).create({ raw });
      view.dispatch(view.state.tr.replaceWith(from, to, node));
    },
    runSlash(id, view) {
      const ctx = ctxRef!;
      const commands = ctx.get(commandsCtx);
      switch (id) {
        case 'file':
          pickFiles(view);
          break;
        case 'icon':
          void options.icons?.add().then((icon) => {
            if (!icon || destroyed) return;
            const node = view.state.schema.nodes.image.create({ src: icon.url, alt: `:${icon.name}:` });
            view.dispatch(view.state.tr.replaceSelectionWith(node));
            view.focus();
          });
          break;
        case 'h1':
        case 'h2':
        case 'h3':
          commands.call(wrapInHeadingCommand.key, Number(id[1]));
          break;
        case 'bullet':
          commands.call(wrapInBulletListCommand.key);
          break;
        case 'ordered':
          commands.call(wrapInOrderedListCommand.key);
          break;
        case 'task': {
          commands.call(wrapInBulletListCommand.key);
          const { $from } = view.state.selection;
          for (let d = $from.depth; d > 0; d--) {
            const node = $from.node(d);
            if (node.type === listItemSchema.type(ctx)) {
              view.dispatch(view.state.tr.setNodeMarkup($from.before(d), undefined, { ...node.attrs, checked: false }));
              break;
            }
          }
          break;
        }
        case 'quote':
          commands.call(wrapInBlockquoteCommand.key);
          break;
        case 'quote-note':
        case 'quote-caution':
        case 'quote-warning':
        case 'quote-message':
          commands.call(wrapInBlockquoteCommand.key);
          setQuoteKind(view, quoteKind(id.slice(6)));
          break;
        case 'code':
          commands.call(createCodeBlockCommand.key);
          break;
        case 'table':
          commands.call(insertTableCommand.key, { row: 3, col: 3 });
          break;
        case 'hr':
          commands.call(insertHrCommand.key);
          break;
      }
    },
  });
  const suggestPlugin = $prose(() => suggest.plugin);

  const wikiKey = new PluginKey('ws-wiki');
  const behaviour = $prose(
    () =>
      new Plugin({
        key: wikiKey,
        view: () => ({
          update(view, prev) {
            if (view.state.doc === prev.doc) return;
            // Small documents report on every change so the draft outside is never behind.
            if (slow) {
              clearTimeout(timer);
              timer = setTimeout(emit, DEBOUNCE_MS);
            } else emit();
          },
        }),
        props: {
          decorations(state) {
            const decos: Decoration[] = [];
            const { doc } = state;
            // Placeholder while the document is one empty paragraph.
            if (options.placeholder && doc.childCount === 1 && doc.firstChild!.isTextblock && doc.firstChild!.content.size === 0) {
              decos.push(Decoration.node(0, doc.firstChild!.nodeSize, { class: 'ws-empty', 'data-placeholder': options.placeholder }));
            }
            if (known) {
              doc.descendants((node: ProseNode, pos: number) => {
                if (node.type.name !== 'wikilink') return;
                const { title } = wikiParts(parseWiki(String(node.attrs.raw)).target);
                if (title && !isRecordCode(title) && !known!.has(title)) {
                  decos.push(Decoration.node(pos, pos + node.nodeSize, { class: 'missing', title: tr('아직 없는 문서 - 누르면 만들 수 있습니다') }));
                }
              });
            }
            return decos.length ? DecorationSet.create(doc, decos) : null;
          },
        },
      }),
  );

  /** Keys that must win over the preset keymaps: view props are asked before any plugin. */
  function handleKeyDown(view: EditorView, e: KeyboardEvent): boolean {
    if (e.isComposing || e.keyCode === 229) return false;
    if (suggest.onKey(view, e)) return true;
    const mod = e.ctrlKey || e.metaKey;
    const { state } = view;
    const { $from, empty } = state.selection;

    if (mod && !e.altKey && (e.key === 's' || e.key === 'S')) {
      // Leave the event alone: the view around the editor may own Ctrl+S. It must see the newest text.
      flush();
      if (options.onSave) {
        e.preventDefault();
        options.onSave();
        return true;
      }
      return false;
    }
    if (mod && e.key === 'Enter' && options.onSave && !isInTable(state)) {
      flush();
      e.preventDefault();
      options.onSave();
      return true;
    }
    if (e.key === 'Escape' && options.onCancel) {
      flush();
      e.preventDefault();
      options.onCancel();
      return true;
    }
    if (mod || e.altKey) return false;

    const inCode = $from.parent.type.spec.code === true;
    if (e.key === 'Enter' && !e.shiftKey && empty) {
      // ```lang + Enter opens a code block (the input rule only reacts to a typed space).
      if ($from.parent.type.name === 'paragraph' && $from.parentOffset === $from.parent.content.size) {
        const m = /^```([\w+#.-]*)$/.exec($from.parent.textContent);
        if (m && $from.parent.childCount === 1) {
          const ctx = ctxRef!;
          const tx = state.tr
            .delete($from.start(), $from.end())
            .setBlockType($from.start(), $from.start(), codeBlockSchema.type(ctx), { language: m[1] });
          view.dispatch(tx.scrollIntoView());
          return true;
        }
      }
      // Two empty lines at the end of a code block leave it.
      if (inCode && $from.parentOffset === $from.parent.content.size && /\n\n$/.test($from.parent.textContent)) {
        const after = $from.after();
        const tx = state.tr.delete($from.pos - 2, $from.pos);
        const at = tx.mapping.map(after);
        tx.insert(at, state.schema.nodes.paragraph.create());
        tx.setSelection(TextSelection.create(tx.doc, at + 1));
        view.dispatch(tx.scrollIntoView());
        return true;
      }
    }
    if (e.key === 'ArrowDown' && !e.shiftKey && empty && inCode && $from.parentOffset === $from.parent.content.size) {
      // Below a code block that ends its container there is nothing to move to: make a line.
      const container = $from.node($from.depth - 1);
      if ($from.index($from.depth - 1) === container.childCount - 1) {
        const after = $from.after();
        const tx = state.tr.insert(after, state.schema.nodes.paragraph.create());
        tx.setSelection(TextSelection.create(tx.doc, after + 1));
        view.dispatch(tx.scrollIntoView());
        return true;
      }
    }
    if (e.key === 'Tab' && !e.shiftKey) {
      if (inCode) {
        view.dispatch(state.tr.insertText('  ').scrollIntoView());
        return true;
      }
      if (isInTable(state)) {
        // Tab in the last cell adds a row, like a word processor.
        if (goToNextCell(1)(state, view.dispatch)) return true;
        ctxRef!.get(commandsCtx).call(addRowAfterCommand.key);
        goToNextCell(1)(view.state, view.dispatch);
        return true;
      }
    }
    if (e.key === 'Backspace' && empty && $from.nodeBefore?.type.name === 'wikilink') {
      // Backspace right after a wiki link opens it up as text again: [[제목] - type ] to close it.
      const raw = String($from.nodeBefore.attrs.raw);
      const from = $from.pos - $from.nodeBefore.nodeSize;
      const tx = state.tr.replaceWith(from, $from.pos, state.schema.text(`[[${raw}]`));
      view.dispatch(tx.setSelection(Selection.near(tx.doc.resolve(from + raw.length + 3), -1)).scrollIntoView());
      return true;
    }
    return false;
  }

  // Not used: empty paragraphs written as <br /> (the read-only renderer shows HTML as text), and
  // heading ids (they change the document on load).
  const skipped = new Set([remarkPreserveEmptyLinePlugin, syncHeadingIdPlugin].flat());

  const editor = Editor.make()
    .config((ctx) => {
      ctxRef = ctx;
      ctx.set(rootCtx, root);
      ctx.set(defaultValueCtx, options.value);
      ctx.set(preserveSourceCtx, true);
      // Blocks that are written anew use the house style of the stored documents.
      ctx.update(remarkStringifyOptionsCtx, (prev) => ({
        ...prev,
        handlers: {
          ...prev.handlers,
          // remark-gfm escapes every "~". A single one is never syntax here (strikethrough needs two,
          // in this editor and in the read-only renderer), and "2\~4개" in the stored text would
          // hide "2~4개" from search.
          text: (node, parent, state, info) =>
            prev.handlers!.text!(node, parent, state, info).replace(/(?<=[^~\\])\\~(?=[^~])/g, '~'),
        },
        bullet: '-' as const,
        rule: '-' as const,
        emphasis: '*' as const,
        strong: '*' as const,
        fence: '`' as const,
        fences: true,
        listItemIndent: 'one' as const,
        incrementListMarker: true,
      }));
      ctx.set(remarkGFMPlugin.options.key, { tablePipeAlign: false, singleTilde: false });
      ctx.update(editorViewOptionsCtx, (prev) => ({
        ...prev,
        attributes: {
          class: 'md ws-prose',
          spellcheck: 'false',
          'aria-label': options.ariaLabel ?? tr('본문'),
          'aria-multiline': 'true',
        },
        handleKeyDown,
        handleDOMEvents: {
          blur: () => {
            flush();
            return false;
          },
          // A click on a wiki link opens it; a plain click inside another link only places the
          // caret and Ctrl/Cmd+click opens it. Handled on the DOM event: this ProseMirror runs
          // handleClickOn only for nodes that are already selected or draggable. The app-wide link
          // handler must not see the click either way.
          click: (view, event) => {
            const a = (event.target as Element | null)?.closest?.('a');
            if (!a || !view.dom.contains(a)) return false;
            event.preventDefault();
            if (event.button !== 0) return false;
            const href = a.getAttribute('href') ?? '';
            const mod = event.ctrlKey || event.metaKey;
            if (a.classList.contains('wikilink') && !a.dataset.wiki && a.dataset.heading) {
              // [[#제목]]: a heading of this document.
              scrollToHeading(view.dom, a.dataset.heading);
            } else if (a.classList.contains('wikilink')) open(href, mod);
            else if (mod && href) open(href, false);
            return false;
          },
        },
      }));
    })
    .use(commonmark.filter((p) => !skipped.has(p)))
    // The plugin for cell selections comes back with tableSizes, after the one that sizes columns.
    .use(gfm.filter((p) => p !== tableEditingPlugin))
    .use(emptyParagraphSafe)
    .use(taskCheckboxPlugin)
    .use(wikiLink)
    .use(quoteKinds)
    .use(tableSizes)
    .use(taskListInputRule)
    .use(arrowInputRules)
    .use(safeImage)
    .use($prose(() => imageResizePlugin()))
    .use($prose(() => tableMenuPlugin()))
    .use(decoratedLink)
    .use(history)
    .use(filesPlugin)
    .use($prose(() => foldPlugin(options.foldKey)))
    .use($prose(() => codeColorsPlugin()))
    .use(
      $prose((ctx) =>
        options.onSubpage
          ? subpagePlugin(options.onSubpage, (title) => wikiLinkSchema.type(ctx).create({ raw: title }))
          : new Plugin({ key: new PluginKey('ws-subpage-off') }),
      ),
    )
    .use(markdownPaste)
    .use(clipboard)
    .use(gapCursorPlugin)
    .use(behaviour)
    .use(suggestPlugin);

  await editor.create();
  const view = editor.ctx.get(editorViewCtx);
  if (options.autofocus) view.focus();

  return {
    view,
    getMarkdown: serialize,
    setMarkdown(markdown) {
      clearTimeout(timer);
      timer = undefined;
      lastEmitted = markdown;
      const focused = view.hasFocus();
      const before = view.state.doc;
      const head = view.state.selection.head;
      // A fresh editor state: the undo history of the replaced version must not bring it back.
      editor.action(replaceAll(markdown, true));
      if (!focused) return;
      // The fresh state builds every plugin view again, and Milkdown's own takes the editable
      // element out of the page while it does: focus and caret are gone. The owner may be in the
      // middle of the text (a version saved elsewhere is taken over unasked), so both come back,
      // the caret at the text it was at; keys typed next must not go nowhere.
      const doc = view.state.doc;
      const pos = caretAfterReplace(before.content, doc.content, head);
      // (the document stays as it is, so nothing is reported as an edit)
      view.dispatch(view.state.tr.setSelection(Selection.near(doc.resolve(pos))));
      view.focus();
    },
    flush,
    focus: (at) => {
      const hit = at ? view.posAtCoords({ left: at.x, top: at.y }) : null;
      if (hit) view.dispatch(view.state.tr.setSelection(Selection.near(view.state.doc.resolve(hit.pos))));
      view.focus();
    },
    setKnownTitles(titles) {
      known = titles;
      if (!destroyed) view.dispatch(view.state.tr.setMeta(wikiKey, true));
    },
    async destroy() {
      destroyed = true;
      clearTimeout(timer);
      await editor.destroy();
    },
  };
}
