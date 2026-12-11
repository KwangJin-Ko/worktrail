<script lang="ts">
  // One place for the three non-content states of a view.
  import type { Snippet } from 'svelte';
  import { errorText } from '../lib/api';
  import { tr } from '../lib/i18n';

  let {
    kind,
    title = '',
    error = null,
    onretry,
    children,
  }: {
    kind: 'loading' | 'empty' | 'error';
    title?: string;
    error?: unknown;
    onretry?: () => void;
    children?: Snippet;
  } = $props();
</script>

{#if kind === 'loading'}
  <div class="loading-line" role="status">{title || tr('불러오는 중…')}</div>
{:else if kind === 'error'}
  <div class="state error" role="alert">
    <strong>{title || tr('불러오지 못했습니다')}</strong>
    <span>{errorText(error)}</span>
    {#if onretry}
      <button class="btn small" onclick={onretry}>{tr('다시 시도')}</button>
    {/if}
  </div>
{:else}
  <div class="state">
    {#if title}<strong>{title}</strong>{/if}
    {@render children?.()}
  </div>
{/if}
