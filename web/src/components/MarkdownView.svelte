<script lang="ts">
  import { tr } from '../lib/i18n';
  // Renders Markdown through the lazily loaded markdown chunk. Output is sanitized there (DOMPurify).
  import { loadMarkdown, renderMarkdownSync } from '../lib/markdown-lazy';
  import { isRecordCode, scrollToHeading } from '../lib/heading-links';

  let {
    source,
    knownTitles = null,
    compact = false,
  }: {
    source: string;
    /** Journal style: section headings rendered as small labels. */
    compact?: boolean;
    /** When given, [[wiki links]] whose title is not in the set are marked as missing. */
    knownTitles?: Set<string> | null;
  } = $props();

  let ready = $state(renderMarkdownSync('') !== null);
  let failed = $state(false);
  let host: HTMLDivElement | undefined = $state();

  $effect(() => {
    if (ready) return;
    loadMarkdown().then(
      () => (ready = true),
      () => (failed = true),
    );
  });

  const html = $derived(ready ? (renderMarkdownSync(source) ?? '') : '');

  $effect(() => {
    // Re-run after each render to flag links to pages that do not exist yet.
    void html;
    if (!host || !knownTitles) return;
    for (const a of host.querySelectorAll<HTMLAnchorElement>('a.wikilink')) {
      const missing = !!a.dataset.wiki && !isRecordCode(a.dataset.wiki) && !knownTitles.has(a.dataset.wiki);
      a.classList.toggle('missing', missing);
      a.title = missing ? tr('아직 없는 문서 - 누르면 만들 수 있습니다') : '';
    }
  });
</script>

{#if failed}
  <pre class="raw">{source}</pre>
{:else if !ready}
  <div class="faint">{tr('본문 표시 준비 중…')}</div>
{:else}
  <!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized in lib/markdown.ts -->
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div
    class="md"
    class:compact
    bind:this={host}
    onclick={(e) => {
      // [[#제목]]: a heading of this text.
      const a = (e.target as Element | null)?.closest?.<HTMLAnchorElement>('a.wikilink');
      if (!a || a.dataset.wiki || !a.dataset.heading || !host) return;
      e.preventDefault();
      e.stopPropagation();
      scrollToHeading(host, a.dataset.heading);
    }}
  >{@html html}</div>
{/if}

<style>
  .raw {
    margin: 0;
    white-space: pre-wrap;
    font-family: var(--font-sans);
  }
</style>
