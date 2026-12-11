<script lang="ts">
  // The progress state of an item (대기 / 진행 중 / 완료 / 취소 / 없음): what puts it on the board.
  // `select` is the compact form for card and document headers, `seg` the one for the properties panel.
  import type { WorkState } from '../lib/types';
  import { WORK_STATES, WORK_STATE_LABEL, isWorkState } from '../lib/labels';
  import { tr } from '../lib/i18n';

  let {
    value,
    onchange,
    variant = 'select',
    allowNone = true,
    disabled = false,
    label = tr('진행 상태'),
  }: {
    value: WorkState | null;
    onchange: (state: WorkState | null) => void;
    variant?: 'select' | 'seg';
    /** A task always has a state, so it gets no "없음". */
    allowNone?: boolean;
    disabled?: boolean;
    label?: string;
  } = $props();

  function pick(v: string): void {
    const next = isWorkState(v) ? v : null;
    if (next !== value) onchange(next);
  }
</script>

{#if variant === 'seg'}
  <div class="seg ws-seg" role="group" aria-label={label}>
    {#each WORK_STATES as st (st)}
      <button type="button" aria-pressed={value === st} {disabled} onclick={() => pick(st)}>
        <span class={`wstate s-${st}`}>{WORK_STATE_LABEL[st]}</span>
      </button>
    {/each}
    {#if allowNone}
      <button type="button" aria-pressed={value === null} {disabled} onclick={() => pick('')} title={tr('보드에 올리지 않음')}>{tr('없음')}</button>
    {/if}
  </div>
{:else}
  <span class={`ws-select wstate s-${value ?? 'none'}`}>
    <select aria-label={label} title={label} value={value ?? ''} {disabled} onchange={(e) => pick(e.currentTarget.value)}>
      {#if allowNone}<option value="">{tr('상태 없음')}</option>{/if}
      {#each WORK_STATES as st (st)}<option value={st}>{WORK_STATE_LABEL[st]}</option>{/each}
    </select>
  </span>
{/if}

<style>
  .ws-seg {
    display: flex;
    flex-wrap: wrap;
  }
  .ws-seg button {
    flex: 1 1 auto;
    padding: 0 6px;
    white-space: nowrap;
  }
  .ws-seg .wstate {
    color: inherit;
    font-weight: inherit;
    font-size: inherit;
  }
  .ws-select {
    height: 24px;
    padding-left: 7px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--surface);
    gap: 0;
  }
  .ws-select:focus-within {
    outline: 2px solid var(--focus);
    outline-offset: -1px;
  }
  .ws-select.s-none {
    border-style: dashed;
    font-weight: 400;
  }
  select {
    height: 22px;
    padding: 0 2px 0 4px;
    border: 0;
    background: transparent;
    color: inherit;
    font-size: 12px;
    font-weight: inherit;
    cursor: pointer;
    outline: none;
  }
  select option {
    color: var(--text);
    background: var(--surface);
    font-weight: 400;
  }
</style>
