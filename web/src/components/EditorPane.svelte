<script lang="ts">
  import { tr } from '../lib/i18n';
  // The Markdown body editor used by 문서, journal entries and the day note. Three ways to edit the
  // same text, switched in the bar and remembered app-wide (lib/editor-mode.svelte.ts):
  //   바로 보기   WYSIWYG (Milkdown, loaded on demand) - formatting is applied while typing
  //   원문        the Markdown source in CodeMirror 6 (loaded on demand)
  //   기본 입력창 a plain <textarea>, the Hangul IME safety net named in the design (section 9)
  // The stored text is Markdown in every mode; switching modes never changes it.
  import { untrack, type Component, type Snippet } from 'svelte';
  import { editorPrefs, setEditorMode, type EditorMode } from '../lib/editor-mode.svelte';
  import MarkdownView from './MarkdownView.svelte';

  type EditorProps = {
    value: string;
    onchange: (v: string) => void;
    placeholder?: string;
    autofocus?: boolean | { x: number; y: number };
    onsave?: () => void;
    oncancel?: () => void;
  };
  type WysiwygProps = EditorProps & {
    onfail?: (e: unknown) => void;
    knownTitles?: Set<string> | null;
    ariaLabel?: string;
    foldKey?: string;
    onsubpage?: (title: string) => Promise<boolean>;
  };
  type WysiwygExports = { flush: () => void };

  let {
    value,
    onchange,
    placeholder = tr('내용을 쓰세요'),
    autofocus = false,
    onsave,
    oncancel,
    onblur,
    knownTitles = null,
    foldKey = undefined,
    onsubpage = undefined,
    storageKey = 'worktrail.editor',
    ariaLabel = tr('본문'),
    bare = false,
    actions,
  }: {
    value: string;
    onchange: (value: string) => void;
    placeholder?: string;
    autofocus?: boolean | { x: number; y: number };
    onsave?: () => void;
    oncancel?: () => void;
    /** Focus left the editor (not fired when it moves between parts of the editor). */
    onblur?: () => void;
    knownTitles?: Set<string> | null;
    /** The preview toggle of the source modes is remembered per editor kind. */
    /** Folds of headings and code blocks are remembered under this name. */
    foldKey?: string;
    /** A heading can be made a document below this one; without it the editor offers no such button. */
    onsubpage?: (title: string) => Promise<boolean>;
    storageKey?: string;
    ariaLabel?: string;
    /** No bar and no fixed height: a small field that grows with its text (the day note). */
    bare?: boolean;
    actions?: Snippet;
  } = $props();

  function readFlag(key: string): boolean {
    try {
      return localStorage.getItem(key) === '1';
    } catch {
      return false;
    }
  }

  let Wysiwyg = $state<Component<WysiwygProps, WysiwygExports> | null>(null);
  let CodeEditor = $state<Component<EditorProps> | null>(null);
  let wysiwygFailed = $state(false);
  let cmFailed = $state(false);
  let wysiwygRef = $state<WysiwygExports | null>(null);
  let preview = $state(untrack(() => readFlag(`${storageKey}.preview`)));
  let paneEl: HTMLDivElement | undefined = $state();

  /** The mode in use: the preference, stepped down when an editor could not be loaded. */
  const shown = $derived.by<EditorMode>(() => {
    // Always the formatted editor; the others are only what is left when it cannot be loaded.
    let m: EditorMode = 'wysiwyg';
    if (m === 'wysiwyg' && wysiwygFailed) m = 'source';
    if (m === 'source' && cmFailed) m = 'plain';
    return m;
  });

  $effect(() => {
    if (shown === 'wysiwyg' && !Wysiwyg) {
      import('./WysiwygEditor.svelte').then(
        (m) => (Wysiwyg = m.default as unknown as Component<WysiwygProps, WysiwygExports>),
        () => (wysiwygFailed = true),
      );
    } else if (shown === 'source' && !CodeEditor) {
      import('./CodeEditor.svelte').then(
        (m) => (CodeEditor = m.default as Component<EditorProps>),
        () => (cmFailed = true),
      );
    }
  });

  // The preview of the source modes lags a little behind typing so long documents stay responsive.
  let previewSource = $state(untrack(() => value));
  $effect(() => {
    const v = value;
    const timer = setTimeout(() => (previewSource = v), 120);
    return () => clearTimeout(timer);
  });

  /** Hand over any change the WYSIWYG editor has not reported yet (call before reading the draft). */
  export function flush(): void {
    wysiwygRef?.flush();
  }

  function pick(m: EditorMode): void {
    flush();
    setEditorMode(m);
  }
  function togglePreview(): void {
    preview = !preview;
    try {
      localStorage.setItem(`${storageKey}.preview`, preview ? '1' : '0');
    } catch {
      /* storage unavailable */
    }
  }

  function textareaKeydown(e: KeyboardEvent): void {
    if (e.isComposing || e.keyCode === 229) return;
    if ((e.ctrlKey || e.metaKey) && (e.key === 's' || e.key === 'Enter')) {
      if (onsave) {
        e.preventDefault();
        onsave();
      }
    } else if (e.key === 'Escape' && oncancel) {
      e.preventDefault();
      oncancel();
    }
  }
  function focusOnMount(node: HTMLTextAreaElement): void {
    if (autofocus) node.focus();
  }
  function autosize(node: HTMLTextAreaElement): void {
    if (!bare) return;
    const fit = () => {
      node.style.height = 'auto';
      node.style.height = `${Math.max(34, node.scrollHeight + 2)}px`;
    };
    fit();
    node.addEventListener('input', fit);
  }
  function focusout(e: FocusEvent): void {
    const next = e.relatedTarget as Node | null;
    if (next && paneEl?.contains(next)) return;
    flush();
    onblur?.();
  }
</script>

<div class="pane" class:bare bind:this={paneEl} onfocusout={focusout} data-mode={shown}>
  {#if !bare && (shown !== 'wysiwyg' || wysiwygFailed || actions)}
    <div class="bar">
      {#if shown !== 'wysiwyg'}
        <button type="button" class="btn ghost small" aria-pressed={preview} onclick={togglePreview} title={tr('원문 옆에 결과를 함께 봅니다')}>{tr('미리보기')}</button>
      {/if}
      {#if wysiwygFailed}<span class="badge warn">{tr('바로 보기 편집기를 불러오지 못해 원문으로 엽니다')}</span>{/if}
      {#if cmFailed}<span class="badge warn">{tr('원문 편집기를 불러오지 못해 기본 입력창을 씁니다')}</span>{/if}
      <span class="spacer"></span>
      {@render actions?.()}
    </div>
  {/if}

  <div class="cols" class:split={!bare && preview && shown !== 'wysiwyg'}>
    <div class="source">
      {#if shown === 'wysiwyg'}
        {#if Wysiwyg}
          <Wysiwyg
            bind:this={wysiwygRef}
            {value}
            {onchange}
            {placeholder}
            {autofocus}
            {onsave}
            {oncancel}
            {knownTitles}
          {foldKey}
            {onsubpage}
            {ariaLabel}
            onfail={() => (wysiwygFailed = true)}
          />
        {:else}
          <div class="loading-line">{tr('편집기 불러오는 중…')}</div>
        {/if}
      {:else if shown === 'source'}
        {#if CodeEditor}
          <CodeEditor {value} {onchange} {placeholder} autofocus={!!autofocus} {onsave} {oncancel} />
        {:else}
          <div class="loading-line">{tr('편집기 불러오는 중…')}</div>
        {/if}
      {:else}
        <textarea
          class="plain"
          {placeholder}
          {value}
          oninput={(e) => onchange(e.currentTarget.value)}
          onkeydown={textareaKeydown}
          use:focusOnMount
          use:autosize
          spellcheck="false"
          aria-label={tr('{label} (마크다운 원문)', { label: ariaLabel })}
        ></textarea>
      {/if}
    </div>
    {#if !bare && preview && shown !== 'wysiwyg'}
      <div class="preview" aria-label={tr('미리보기')}>
        {#if previewSource.trim()}
          <MarkdownView source={previewSource} {knownTitles} />
        {:else}
          <p class="faint">{tr('미리볼 내용이 없습니다.')}</p>
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .pane {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
    container-type: inline-size;
  }
  .pane.bare {
    height: auto;
  }
  .bar {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--border);
    background: var(--surface);
  }
  .cols {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
  }
  .cols.split {
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  }
  .source,
  .preview {
    min-height: 0;
    overflow: auto;
    background: var(--surface);
  }
  .bare .source {
    overflow: visible;
    background: transparent;
  }
  .cols.split .preview {
    border-left: 1px solid var(--border);
    background: var(--bg);
  }
  .preview {
    padding: 14px 18px 40px;
  }
  .plain {
    display: block;
    width: 100%;
    height: 100%;
    min-height: 200px;
    padding: 14px 18px;
    border: 0;
    outline: 0;
    resize: none;
    background: transparent;
    font-family: var(--font-sans);
    font-size: 14px;
    line-height: 1.65;
  }
  .bare .plain {
    min-height: 34px;
    padding: 6px 10px;
    overflow: hidden;
  }
  /* The day note: compact paddings for whichever editor is in use. */
  .bare :global(.ws-wysiwyg) {
    height: auto;
    overflow: visible;
  }
  .bare :global(.ws-prose) {
    padding: 6px 10px;
    font-size: 14px;
    line-height: 1.6;
  }
  .bare :global(.cm-content) {
    padding: 6px 10px;
  }
  .bare :global(.loading-line) {
    padding: 6px 10px;
  }
  @container (max-width: 620px) {
    .cols.split {
      grid-template-columns: minmax(0, 1fr);
      grid-template-rows: minmax(0, 1fr) minmax(0, 1fr);
    }
    .cols.split .preview {
      border-left: 0;
      border-top: 1px solid var(--border);
    }
  }
</style>
