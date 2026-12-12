<script lang="ts">
  import TitleText from './TitleText.svelte';
  // Revision history of one item with restore. Every PATCH writes a revision on the server.
  import { api } from '../lib/api';
  import type { Item, Revision } from '../lib/types';
  import { fmtDateTime } from '../lib/time';
  import { toastError, tz } from '../lib/stores.svelte';
  import Icon from './Icon.svelte';
  import MarkdownView from './MarkdownView.svelte';
  import StateBox from './StateBox.svelte';
  import { tr } from '../lib/i18n';

  let {
    itemId,
    onclose,
    onrestored,
  }: {
    itemId: string;
    onclose: () => void;
    onrestored: (item: Item) => void;
  } = $props();

  let dialog: HTMLDialogElement | undefined = $state();
  let revisions = $state<Revision[] | null>(null);
  let error = $state<unknown>(null);
  let selected = $state<Revision | null>(null);
  let restoring = $state(false);
  let showSource = $state(false);

  // `mcp`: written by Claude through the tools of the MCP endpoint.
  const ACTOR = { user: tr('직접 수정'), hook: tr('자동 기록'), mcp: tr('Claude 가 수정') } as const;

  // The id as a value. A caller may hand it over as a property of an object that is made anew
  // whenever its list is loaded again (the documents view does, every half minute); read as it
  // comes, each of those would look like another item and reset the dialog under the owner's hand.
  const id = $derived(itemId);
  // Which item the list on screen is of (not reactive: only load() looks at it).
  let listed: string | null = null;

  async function load(): Promise<void> {
    const of = id;
    // The same item again (after an error, or handed over again): the list stays on screen and
    // the row the owner chose stays chosen, so that 복원 restores what is shown.
    const again = listed === of;
    error = null;
    if (!again) {
      revisions = null;
      selected = null;
    }
    try {
      const list = await api.revisions(of);
      if (of !== id) return;
      const chosen = again ? selected?.id : undefined;
      revisions = list;
      listed = of;
      selected = list.find((r) => r.id === chosen) ?? list[0] ?? null;
    } catch (e) {
      if (of === id) error = e;
    }
  }

  $effect(() => {
    void id;
    void load();
  });

  $effect(() => {
    if (dialog && !dialog.open) dialog.showModal();
  });

  async function restore(): Promise<void> {
    if (!selected || restoring) return;
    restoring = true;
    try {
      const item = await api.restoreRevision(id, selected.id);
      onrestored(item);
      onclose();
    } catch (e) {
      toastError(e, tr('복원하지 못했습니다.'));
    } finally {
      restoring = false;
    }
  }
</script>

<dialog class="dialog" bind:this={dialog} onclose={onclose} aria-labelledby="rev-title">
  <div class="dialog-head">
    <h2 id="rev-title">{tr('수정 이력')}</h2>
    <span class="spacer"></span>
    <button class="btn ghost icon" onclick={() => dialog?.close()} aria-label={tr('닫기')}><Icon name="close" /></button>
  </div>
  {#if error}
    <StateBox kind="error" {error} onretry={load} />
  {:else if revisions === null}
    <StateBox kind="loading" />
  {:else if revisions.length === 0}
    <StateBox kind="empty" title={tr('아직 이력이 없습니다')}>
      <span>{tr('항목을 고치면 고치기 전 상태가 여기에 남습니다.')}</span>
    </StateBox>
  {:else}
    <div class="body">
      <ul class="list">
        {#each revisions as r (r.id)}
          <li>
            <button class:active={selected?.id === r.id} onclick={() => (selected = r)}>
              <span class="when mono">{fmtDateTime(r.rev_at, tz())}</span>
              <span class="muted">{ACTOR[r.actor] ?? r.actor}</span>
            </button>
          </li>
        {/each}
      </ul>
      <div class="detail">
        {#if selected}
          <div class="row wrap top">
            <strong class="title"><TitleText text={selected.snapshot.title || tr('(제목 없음)')} /></strong>
            <span class="spacer"></span>
            <button class="btn small" aria-pressed={showSource} onclick={() => (showSource = !showSource)}>{tr('원문')}</button>
            <button class="btn small primary" onclick={restore} disabled={restoring}>
              <Icon name="history" size={12} />{tr('이 상태로 복원')}
            </button>
          </div>
          <div class="row wrap chips">
            {#each selected.snapshot.tags as t (t)}<span class="chip tag">{t}</span>{/each}
            {#if selected.snapshot.project}<span class="chip project">{selected.snapshot.project}</span>{/if}
          </div>
          <div class="snap">
            {#if showSource}
              <pre class="src">{selected.snapshot.body_md}</pre>
            {:else if selected.snapshot.body_md.trim()}
              <MarkdownView source={selected.snapshot.body_md} />
            {:else}
              <p class="faint">{tr('본문이 비어 있던 상태입니다.')}</p>
            {/if}
          </div>
          <p class="note faint">{tr('복원하면 지금 상태도 이력에 남으므로 다시 되돌릴 수 있습니다.')}</p>
        {/if}
      </div>
    </div>
  {/if}
</dialog>

<style>
  .body {
    display: grid;
    grid-template-columns: 210px minmax(0, 1fr);
    min-height: 320px;
    max-height: calc(100vh - 140px);
  }
  .list {
    margin: 0;
    padding: 6px;
    list-style: none;
    border-right: 1px solid var(--border);
    overflow: auto;
  }
  .list button {
    display: grid;
    gap: 1px;
    width: 100%;
    padding: 6px 8px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    font-size: 12.5px;
    text-align: left;
    cursor: pointer;
  }
  .list button:hover {
    background: var(--surface-2);
  }
  .list button.active {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .detail {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
    padding: 12px 14px;
    overflow: auto;
  }
  .top {
    align-items: center;
  }
  .title {
    font-size: 14px;
  }
  .chips:empty {
    display: none;
  }
  .snap {
    flex: 1;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--bg);
    overflow: auto;
  }
  .src {
    margin: 0;
    white-space: pre-wrap;
  }
  .note {
    font-size: 12px;
  }
  @media (max-width: 640px) {
    .body {
      grid-template-columns: minmax(0, 1fr);
    }
    .list {
      border-right: 0;
      border-bottom: 1px solid var(--border);
      max-height: 140px;
    }
  }
</style>
