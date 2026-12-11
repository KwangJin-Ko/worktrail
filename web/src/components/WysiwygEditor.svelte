<script lang="ts">
  import { tr } from '../lib/i18n';
  // 바로 보기: the Markdown body edited in its rendered form. This file is only reached through a
  // dynamic import, so Milkdown/ProseMirror stay out of the first-screen bundle.
  import { onMount, tick, untrack } from 'svelte';
  import '@milkdown/kit/prose/view/style/prosemirror.css';
  import '@milkdown/kit/prose/gapcursor/style/gapcursor.css';
  import '@milkdown/kit/prose/tables/style/tables.css';
  import '../lib/wysiwyg/editor.css';
  import { createWysiwyg, type WysiwygHandle } from '../lib/wysiwyg/editor';
  import { navigate } from '../lib/router.svelte';
  import { api, uploadFile } from '../lib/api';
  import { refreshIcons } from '../lib/icons.svelte';
  import { fmtBytes } from '../lib/file-links';
  import { toast, toastError } from '../lib/stores.svelte';
  import { headingsOf } from '../lib/heading-links';
  import { codeOf } from '../lib/labels';

  /** Store a dropped, pasted or chosen file; the editor writes the link when this resolves. */
  async function onUpload(file: File): Promise<{ url: string; name: string }> {
    toast(tr('‘{name}’ 올리는 중… ({size})', { name: file.name, size: fmtBytes(file.size) }), 'info', Math.max(4000, file.size / 200));
    try {
      const stored = await uploadFile(file);
      toast(tr('‘{name}’ 을(를) 올렸습니다.', { name: stored.name }));
      return stored;
    } catch (e) {
      toastError(e, tr('‘{name}’ 을(를) 올리지 못했습니다.', { name: file.name }));
      throw e;
    }
  }

  // The owner's own icons (":이름"): the list, and registering a picture under a name.
  const pickImage = (): Promise<File | null> =>
    new Promise((resolve) => {
      const input = document.createElement('input');
      input.type = 'file';
      input.accept = 'image/png,image/jpeg,image/gif,image/webp';
      input.onchange = () => resolve(input.files?.[0] ?? null);
      input.oncancel = () => resolve(null);
      input.click();
    });
  const icons = {
    list: () => refreshIcons(),
    async add() {
      const file = await pickImage();
      if (!file) return null;
      const stem = file.name.replace(/\.[^.]+$/, '').replace(/[\s:\[\]()!\/\\]+/g, '-').slice(0, 24);
      const name = window.prompt(tr('아이콘 이름 (본문에서 :이름 으로 넣습니다. 빈칸 없이 24자까지)'), stem)?.trim();
      if (!name) return null;
      try {
        const stored = await uploadFile(file);
        const icon = await api.putIcon(name, stored.id);
        void refreshIcons();
        toast(tr('아이콘 ‘:{name}’ 을(를) 등록했습니다.', { name: icon.name }));
        return icon;
      } catch (e) {
        toastError(e, tr('아이콘을 등록하지 못했습니다.'));
        return null;
      }
    },
  };

  // What the "[[" list offers: the documents and, for one of them, its heading lines.
  const linkSource = {
    titles: async () => (knownTitles ? [...knownTitles] : (await api.listItemsLite({ kind: 'page' })).map((p) => p.title)).filter(Boolean),
    records: async () => {
      const seen = new Set<string>();
      return (await api.listItemsLite({ kind: 'entry' }))
        .filter((e) => /^CC-\d+$/.test(codeOf(e)))
        .sort((a, b) => (b.start_at ?? '').localeCompare(a.start_at ?? ''))
        .filter((e) => !seen.has(codeOf(e)) && seen.add(codeOf(e)))
        .map((e) => ({ code: codeOf(e), title: e.title }));
    },
    headings: async (title: string) => {
      const [page] = await api.listItems({ title, limit: 1 });
      return page ? headingsOf(page.body_md ?? '').map((h) => h.text) : [];
    },
  };

  let {
    value,
    onchange,
    placeholder = '',
    autofocus = false,
    onsave,
    oncancel,
    onfail,
    knownTitles = null,
    ariaLabel = tr('본문'),
    foldKey = undefined,
    onsubpage = undefined,
  }: {
    value: string;
    onchange: (value: string) => void;
    placeholder?: string;
    autofocus?: boolean | { x: number; y: number };
    onsave?: () => void;
    oncancel?: () => void;
    /** The editor could not start; the caller falls back to the source editor. */
    onfail?: (error: unknown) => void;
    knownTitles?: Set<string> | null;
    ariaLabel?: string;
    foldKey?: string;
    /** Make a document below this one out of a heading (see WysiwygOptions.onSubpage). */
    onsubpage?: (title: string) => Promise<boolean>;
  } = $props();

  let host: HTMLDivElement;
  let handle = $state.raw<WysiwygHandle | null>(null);
  // The last text this editor reported (or was given), to tell our own edits from outside changes.
  let lastEmitted = untrack(() => value);

  onMount(() => {
    let gone = false;
    createWysiwyg(host, {
      value: lastEmitted,
      placeholder,
      ariaLabel,
      autofocus: autofocus === true,
      knownTitles,
      linkSource,
      onUpload,
      icons,
      foldKey,
      onSubpage: onsubpage ? (title) => onsubpage(title) : undefined,
      onChange: (markdown) => {
        lastEmitted = markdown;
        onchange(markdown);
      },
      onSave: onsave ? () => onsave?.() : undefined,
      onCancel: oncancel ? () => oncancel?.() : undefined,
      onNavigate: (href) => navigate(href),
    }).then(
      (h) => {
        if (gone) return void h.destroy();
        handle = h;
        // A point to put the caret at: only once the loading line is gone and the text is in its place.
        if (typeof autofocus === 'object') void tick().then(() => !gone && h.focus(autofocus));
      },
      (e) => {
        if (!gone) onfail?.(e);
      },
    );
    return () => {
      gone = true;
      // No last-moment onchange here: the owner of the draft may already show another document.
      void handle?.destroy();
    };
  });

  // Outside changes (a revision restored, a conflict resolved) replace the document.
  $effect(() => {
    const incoming = value;
    if (!handle || incoming === lastEmitted) return;
    lastEmitted = incoming;
    handle.setMarkdown(incoming);
  });

  $effect(() => {
    handle?.setKnownTitles(knownTitles);
  });

  /** Deliver a change that is still waiting (large documents report with a short delay). */
  export function flush(): void {
    handle?.flush();
  }
</script>

<div class="ws-wysiwyg" bind:this={host}>
  {#if !handle}<div class="loading-line">{tr('편집기 불러오는 중…')}</div>{/if}
</div>
