<script lang="ts">
  // The trash of the documents: what was deleted, and putting it back.
  import { api } from '../lib/api';
  import { codeOf } from '../lib/labels';
  import type { Item, ItemLite } from '../lib/types';
  import { fmtDateTime } from '../lib/time';
  import { toast, toastError, tz } from '../lib/stores.svelte';
  import { trashRows, type TrashRow } from '../lib/tree';
  import { tr } from '../lib/i18n';
  import Icon from './Icon.svelte';
  import StateBox from './StateBox.svelte';
  import TitleText from './TitleText.svelte';

  let { onclose, onrestored }: { onclose: () => void; onrestored: (item: Item) => void } = $props();

  let dialog: HTMLDialogElement | undefined = $state();
  let rows = $state<TrashRow<ItemLite>[] | null>(null);
  let error = $state<unknown>(null);
  let restoring = $state<string | null>(null);

  async function load(): Promise<void> {
    error = null;
    try {
      rows = trashRows(await api.listItemsLite({ kind: 'page', include_deleted: true }));
    } catch (e) {
      error = e;
    }
  }
  $effect(() => {
    void load();
  });
  $effect(() => {
    if (dialog && !dialog.open) dialog.showModal();
  });

  async function restore(row: TrashRow<ItemLite>): Promise<void> {
    if (restoring) return;
    restoring = row.item.id;
    try {
      const item = await api.restoreItem(row.item.id);
      toast(tr('‘{name}’ 문서를 되살렸습니다.', { name: item.title || tr('제목 없는 문서') }));
      onrestored(item);
      dialog?.close();
    } catch (e) {
      toastError(e, tr('되살리지 못했습니다.'));
    } finally {
      restoring = null;
    }
  }
</script>

<dialog class="dialog trash" bind:this={dialog} {onclose} aria-labelledby="trash-title">
  <div class="dialog-head">
    <h2 id="trash-title">{tr('휴지통')}</h2>
    <span class="spacer"></span>
    <button class="btn ghost icon" onclick={() => dialog?.close()} aria-label={tr('닫기')}><Icon name="close" /></button>
  </div>
  {#if error}
    <StateBox kind="error" {error} onretry={load} />
  {:else if rows === null}
    <StateBox kind="loading" />
  {:else if rows.length === 0}
    <StateBox kind="empty" title={tr('휴지통이 비어 있습니다')} />
  {:else}
    <ul>
      {#each rows as row (row.item.id)}
        <li>
          <span class="what">
            <span class="name">{#if codeOf(row.item)}<span class="code">{codeOf(row.item)}</span>{/if}<TitleText text={row.item.title || tr('제목 없는 문서')} /></span>
            <span class="faint when">
              {tr('{time} 삭제', { time: fmtDateTime(row.item.deleted_at, tz()) })}{#if row.below > 0}{' · '}{tr('하위 문서 {n}개 포함', { n: row.below })}{/if}
            </span>
          </span>
          <button class="btn small" onclick={() => restore(row)} disabled={restoring !== null}><Icon name="history" size={12} />{tr('되살리기')}</button>
        </li>
      {/each}
    </ul>
  {/if}
</dialog>

<style>
  .trash {
    width: min(560px, calc(100vw - 32px));
  }
  ul {
    margin: 0;
    padding: 6px;
    max-height: min(60vh, 520px);
    list-style: none;
    overflow: auto;
  }
  li {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
  }
  li:hover {
    background: var(--surface-2);
  }
  .what {
    flex: 1;
    display: grid;
    gap: 1px;
    min-width: 0;
  }
  .name {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .when {
    font-size: 12px;
  }
</style>
