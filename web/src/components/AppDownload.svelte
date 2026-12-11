<script lang="ts">
  // "앱 받기" at the bottom right: shown in a browser on Windows while the server has an app to
  // hand out. Not inside the app itself (it marks its pages with `window.worktrailApp`).
  import { onMount } from 'svelte';
  import { tr } from '../lib/i18n';

  const HIDE_KEY = 'worktrail.app-download.hidden';
  let version = $state<string | null>(null);
  let hidden = $state(false);

  const inApp = (): boolean => typeof (window as { worktrailApp?: unknown }).worktrailApp !== 'undefined';
  const onWindows = (): boolean => /Windows/i.test(navigator.userAgent);

  onMount(() => {
    if (inApp() || !onWindows()) return;
    void (async () => {
      try {
        const res = await fetch('/app/latest.json', { cache: 'no-store' });
        if (!res.ok) return;
        const latest = (await res.json()) as { version?: unknown };
        if (typeof latest.version !== 'string') return;
        // Hidden until a newer version than the one that was dismissed is handed out.
        hidden = localStorage.getItem(HIDE_KEY) === latest.version;
        version = latest.version;
      } catch {
        // no app to offer
      }
    })();
  });

  function hide(): void {
    hidden = true;
    try {
      if (version) localStorage.setItem(HIDE_KEY, version);
    } catch {
      // stays hidden for this visit only
    }
  }
</script>

{#if version && !hidden}
  <div class="app-download">
    <a href="/app/worktrail-app.exe" download title={tr('윈도우 앱 {version} 내려받기', { version })}>
      <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"
        ><path d="M8 2v8m0 0-3-3m3 3 3-3M3 13h10" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" /></svg
      >
      <span>{tr('앱 받기')}</span>
      <span class="v">{version}</span>
    </a>
    <button type="button" onclick={hide} aria-label={tr('앱 받기 버튼 숨기기')} title={tr('숨기기')}>×</button>
  </div>
{/if}

<style>
  .app-download {
    position: fixed;
    right: 16px;
    bottom: 16px;
    z-index: 40;
    display: flex;
    align-items: stretch;
    border: 1px solid var(--border-strong);
    border-radius: 999px;
    background: var(--surface);
    box-shadow: 0 2px 8px rgb(0 0 0 / 0.12);
    font-size: 12.5px;
    overflow: hidden;
  }
  a {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 6px 6px 12px;
    color: var(--text);
    text-decoration: none;
    font-weight: 600;
  }
  a:hover {
    background: var(--surface-2);
  }
  .v {
    color: var(--text-3);
    font-weight: 400;
  }
  button {
    padding: 0 10px 0 6px;
    border: 0;
    background: transparent;
    color: var(--text-3);
    font-size: 14px;
    line-height: 1;
    cursor: pointer;
  }
  button:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  @media print {
    .app-download {
      display: none;
    }
  }
</style>
