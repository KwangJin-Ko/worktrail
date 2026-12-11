<script lang="ts">
  import { tr } from '../lib/i18n';
  // CodeMirror 6 Markdown source editor. This file is only reached through a dynamic import,
  // so CodeMirror stays out of the first-screen bundle.
  import { onMount, untrack } from 'svelte';
  import { EditorState } from '@codemirror/state';
  import { EditorView, keymap, placeholder as cmPlaceholder } from '@codemirror/view';
  import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
  import {
    HighlightStyle, Language, LanguageSupport, defineLanguageFacet, languageDataProp, syntaxHighlighting,
  } from '@codemirror/language';
  import { GFM, parser as markdownParser } from '@lezer/markdown';
  import { tags as t } from '@lezer/highlight';
  import { listContinuation } from '../lib/list-continue';

  let {
    value,
    onchange,
    placeholder = '',
    autofocus = false,
    onsave,
    oncancel,
  }: {
    value: string;
    onchange: (value: string) => void;
    placeholder?: string;
    autofocus?: boolean;
    onsave?: () => void;
    oncancel?: () => void;
  } = $props();

  let host: HTMLDivElement;
  let view: EditorView | undefined;
  // The last text this editor reported, to tell our own edits from outside changes.
  let lastEmitted = untrack(() => value);

  // A lean Markdown language: the lezer parser without the nested HTML/JS/CSS languages
  // that @codemirror/lang-markdown would pull in.
  const data = defineLanguageFacet({});
  const mdLanguage = new Language(
    data,
    markdownParser.configure([GFM, { props: [languageDataProp.add({ Document: data })] }]),
    [],
    'markdown',
  );

  const highlight = HighlightStyle.define([
    { tag: t.heading1, fontSize: '1.3em', fontWeight: '700' },
    { tag: t.heading2, fontSize: '1.12em', fontWeight: '700' },
    { tag: [t.heading3, t.heading4, t.heading5, t.heading6], fontWeight: '700' },
    { tag: t.strong, fontWeight: '700' },
    { tag: t.emphasis, fontStyle: 'italic' },
    { tag: t.strikethrough, textDecoration: 'line-through' },
    { tag: [t.link, t.url], color: 'var(--accent)' },
    { tag: t.monospace, fontFamily: 'var(--font-mono)', color: 'var(--actual)' },
    { tag: t.quote, color: 'var(--text-2)' },
    { tag: [t.processingInstruction, t.meta, t.contentSeparator, t.labelName], color: 'var(--text-3)' },
  ]);

  // Colors come from the app's CSS variables, so the editor follows the light/dark theme by itself.
  const theme = EditorView.theme({
    '&': { height: '100%', fontSize: '14px', color: 'var(--text)', backgroundColor: 'transparent' },
    '&.cm-focused': { outline: 'none' },
    '.cm-scroller': { fontFamily: 'var(--font-sans)', lineHeight: '1.65', overflow: 'auto' },
    '.cm-content': { padding: '14px 18px 40px', caretColor: 'var(--text)' },
    '.cm-line': { padding: '0' },
    '.cm-cursor': { borderLeftColor: 'var(--text)' },
    '.cm-placeholder': { color: 'var(--text-3)' },
  });

  onMount(() => {
    view = new EditorView({
      parent: host,
      state: EditorState.create({
        doc: lastEmitted,
        extensions: [
          history(),
          keymap.of([
            {
              key: 'Enter',
              run: (v) => {
                const sel = v.state.selection.main;
                if (!sel.empty) return false;
                const line = v.state.doc.lineAt(sel.head);
                if (sel.head !== line.to) return false;
                const next = listContinuation(line.text);
                if (!next) return false;
                if (next.kind === 'clear') {
                  v.dispatch({ changes: { from: line.from, to: line.to, insert: '' }, userEvent: 'delete' });
                } else {
                  v.dispatch({
                    changes: { from: sel.head, insert: next.text },
                    selection: { anchor: sel.head + next.text.length },
                    scrollIntoView: true,
                    userEvent: 'input',
                  });
                }
                return true;
              },
            },
            {
              key: 'Mod-s',
              preventDefault: true,
              run: () => {
                onsave?.();
                return true;
              },
            },
            {
              key: 'Mod-Enter',
              run: () => {
                if (!onsave) return false;
                onsave();
                return true;
              },
            },
            {
              key: 'Escape',
              run: () => {
                if (!oncancel) return false;
                oncancel();
                return true;
              },
            },
            indentWithTab,
            ...defaultKeymap,
            ...historyKeymap,
          ]),
          new LanguageSupport(mdLanguage),
          syntaxHighlighting(highlight),
          EditorView.lineWrapping,
          cmPlaceholder(placeholder),
          theme,
          EditorView.contentAttributes.of({ 'aria-label': tr('마크다운 원문'), spellcheck: 'false' }),
          EditorView.updateListener.of((u) => {
            if (!u.docChanged) return;
            lastEmitted = u.state.doc.toString();
            onchange(lastEmitted);
          }),
        ],
      }),
    });
    if (autofocus) view.focus();
    return () => view?.destroy();
  });

  // Outside changes (another page opened, a revision restored, a conflict resolved) replace the document.
  $effect(() => {
    const incoming = value;
    if (!view || incoming === lastEmitted) return;
    lastEmitted = incoming;
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: incoming } });
  });
</script>

<div class="cm-host" bind:this={host}></div>

<style>
  .cm-host {
    height: 100%;
    min-height: 0;
  }
</style>
