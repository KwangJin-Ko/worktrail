<script lang="ts">
  import TitleText from './TitleText.svelte';
  import type { SearchResult } from '../lib/types';
  import { KIND_LABEL, SOURCE_LABEL, WORK_STATE_LABEL, itemHref, codeOf } from '../lib/labels';
  import { cleanSnippet, snippetToHtml } from '../lib/snippet';
  import { fmtDayRange, fmtTimeRange } from '../lib/time';
  import { tz } from '../lib/stores.svelte';
  import { tr } from '../lib/i18n';
  import ProjectChip from './ProjectChip.svelte';

  let { result, active = false, compact = false }: { result: SearchResult; active?: boolean; compact?: boolean } = $props();

  const item = $derived(result.item);
  // cleanSnippet takes the Markdown marks out (text in, text out). snippetToHtml then escapes the
  // text and only after that inserts <mark>, so {@html} is safe here.
  const html = $derived(snippetToHtml(cleanSnippet(result.snippet, item.title)));
</script>

<a class="row-link" class:active class:compact href={itemHref(item)} aria-current={active ? 'true' : undefined}>
  <span class={`badge kind k-${item.kind}`}>{KIND_LABEL[item.kind]}</span>
  <span class="main">
    <span class="title">{#if codeOf(item)}<span class="code">{codeOf(item)}</span> {/if}<TitleText text={item.title || tr('(제목 없는 {kind})', { kind: KIND_LABEL[item.kind].toLowerCase() })} /></span>
    {#if html}
      <!-- eslint-disable-next-line svelte/no-at-html-tags -->
      <span class="snippet">{@html html}</span>
    {/if}
  </span>
  <span class="side">
    {#if item.work_state}<span class={`wstate s-${item.work_state}`} title={tr('진행 상태 (보드)')}>{WORK_STATE_LABEL[item.work_state]}</span>{/if}
    {#if item.start_at}<span class="mono faint">{item.all_day ? fmtDayRange(item.start_at, item.end_at, tz()) : fmtTimeRange(item.start_at, item.end_at, tz())}</span>{/if}
    {#if item.project}<ProjectChip name={item.project} nested />{/if}
    {#if !compact}
      {#each item.tags.slice(0, 3) as t (t)}<span class="chip tag">{t}</span>{/each}
      {#if item.source !== 'manual'}<span class="badge">{SOURCE_LABEL[item.source]}</span>{/if}
    {/if}
  </span>
</a>

<style>
  .row-link {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 7px 10px;
    border-radius: var(--radius-sm);
    color: var(--text);
    text-decoration: none;
  }
  .row-link:hover,
  .row-link.active {
    background: var(--surface-2);
  }
  .row-link.active {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .kind {
    flex: none;
    width: 58px;
    justify-content: center;
    margin-top: 2px;
  }
  .k-entry {
    border-color: transparent;
    background: var(--actual-soft);
    color: var(--actual-soft-text);
  }
  .k-page {
    border-color: transparent;
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .main {
    flex: 1;
    min-width: 0;
    display: grid;
    gap: 1px;
  }
  .title {
    font-weight: 600;
  }
  .snippet {
    color: var(--text-2);
    font-size: 12.5px;
    line-height: 1.5;
  }
  .compact .snippet {
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  .side {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    align-items: center;
    gap: 4px;
    max-width: 40%;
    font-size: 12px;
  }
</style>
