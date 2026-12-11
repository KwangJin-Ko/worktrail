<script lang="ts">
  import TitleText from './TitleText.svelte';
  // Name of a row in the Gantt grid, and the text on its bar: the document number as a small
  // badge, then the title. `row` comes from the grid, `data` from the chart.
  type Named = Record<string, unknown>;
  let { row, data }: { row?: Named; data?: Named } = $props();
  const item = $derived(row ?? data ?? {});
  const fullCode = $derived(typeof item.code === 'string' ? item.code : '');
  // The list shows a child's own part of the number; the bar shows the whole number.
  const shown = $derived(row && typeof row.gridCode === 'string' ? row.gridCode : fullCode);
  // Very long numbers are cut so the title keeps its room.
  const limit = $derived(row ? 10 : 14);
  const code = $derived([...shown].length > limit ? `${[...shown].slice(0, limit).join('')}…` : shown);
  const text = $derived(typeof item.text === 'string' ? item.text : '');
  const slot = $derived(typeof row?.codeSlot === 'number' ? row.codeSlot : 0);
  // On a bar the state is named too, so the bar can take the state's color.
  const state = $derived(data && typeof item.state === 'string' ? item.state : '');
</script>

<span class="gantt-name {state ? `st-${state}` : ''}" class:on-bar={!!data}>
  {#if row && Number(row.$level) > 1}<i class="child" aria-hidden="true"></i>{/if}
  {#if row && slot > 0}
    <!-- A slot of one width for all rows of a level, so their titles start at the same place. -->
    <span class="slot" style="width: {slot}px">{#if code}<span class="gantt-code" title={fullCode}>{code}</span>{/if}</span>
  {:else if code}<span class="gantt-code" title={fullCode}>{code}</span>{/if}<span class="t"><TitleText text={text} /></span>
</span>

<style>
  .gantt-name {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    max-width: 100%;
    vertical-align: middle;
  }
  .gantt-name.on-bar {
    position: relative;
    z-index: 1;
    width: 100%;
    height: 100%;
    justify-content: center;
    padding: 0 6px;
    box-sizing: border-box;
    overflow: hidden;
    white-space: nowrap;
  }
  .slot {
    flex: none;
    display: inline-flex;
    overflow: hidden;
  }
  /* Marks a row that belongs to the one above it: a corner drawn from its parent. */
  .child {
    flex: none;
    width: 9px;
    height: 9px;
    margin: -5px 0 0 0;
    border-left: 1.5px solid var(--text-3);
    border-bottom: 1.5px solid var(--text-3);
    border-bottom-left-radius: 3px;
  }
  .t {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .gantt-code {
    flex: none;
    padding: 0 5px;
    border: 1px solid var(--border-strong);
    border-radius: 4px;
    background: var(--surface);
    color: var(--text-2);
    font-family: var(--font-mono);
    font-size: 10.5px;
    font-weight: 600;
    line-height: 16px;
    white-space: nowrap;
  }
</style>
