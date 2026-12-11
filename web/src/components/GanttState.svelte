<script lang="ts">
  // State of a row in the Gantt grid: a dot in the state's color (the same hue as its bar), then the label.
  let { row }: { row?: Record<string, unknown> } = $props();
  const state = $derived(typeof row?.state === 'string' ? row.state : '');
  const label = $derived(typeof row?.statusLabel === 'string' ? row.statusLabel : '');
</script>

<span class="gantt-state st-{state || 'none'}"><i></i>{label}</span>

<style>
  .gantt-state {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    color: color-mix(in srgb, var(--gs, var(--text-2)) 75%, var(--text));
    font-weight: 600;
    white-space: nowrap;
  }
  i {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--gs, var(--text-3));
  }
</style>
