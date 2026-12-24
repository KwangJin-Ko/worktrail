<script lang="ts">
  import { dismissToast, toasts } from '../lib/stores.svelte';
  import Icon from './Icon.svelte';
  import { tr } from '../lib/i18n';
</script>

<div class="toasts" aria-live="polite">
  {#each toasts.list as t (t.id)}
    <div class="toast" class:error={t.kind === 'error'} role={t.kind === 'error' ? 'alert' : 'status'}>
      <span>{t.text}</span>
      {#if t.action}
        {@const action = t.action}
        <button
          class="btn small"
          onclick={() => {
            action.run();
            dismissToast(t.id);
          }}>{action.label}</button
        >
      {/if}
      <button class="btn ghost icon small" onclick={() => dismissToast(t.id)} aria-label={tr('알림 닫기')}>
        <Icon name="close" size={12} />
      </button>
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    left: 50%;
    bottom: calc(20px + env(safe-area-inset-bottom));
    z-index: 60;
    display: grid;
    gap: 6px;
    transform: translateX(-50%);
    width: max-content;
    max-width: calc(100vw - 32px);
  }
  .toast {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 6px 6px 12px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow);
    font-size: 13px;
  }
  .toast.error {
    border-color: var(--fail);
    background: var(--fail-soft);
  }
</style>
