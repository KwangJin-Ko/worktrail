<script lang="ts">
  // Ctrl/Cmd+K: search from anywhere. Enter opens the highlighted result in its own view.
  import { api, errorText } from '../lib/api';
  import type { SearchResult } from '../lib/types';
  import { itemHref } from '../lib/labels';
  import { navigate } from '../lib/router.svelte';
  import { palette } from '../lib/stores.svelte';
  import { isKorean, tr } from '../lib/i18n';
  import Icon from './Icon.svelte';
  import SearchResultRow from './SearchResultRow.svelte';

  const LIMIT = 8;
  const JUMPS = [
    { label: tr('오늘'), href: '/today' },
    { label: tr('오늘 일지'), href: '/journal' },
    { label: isKorean ? '프로젝트' : 'Projects', href: '/projects' },
    { label: isKorean ? '문서' : 'Documents', href: '/pages' },
    { label: tr('보드'), href: '/board' },
    { label: tr('타임테이블'), href: '/timetable' },
    { label: tr('간트'), href: '/gantt' },
    { label: tr('검색 화면 (필터)'), href: '/search' },
  ];
  // The words around the key caps in the footer.
  const moveParts = tr('{keys} 이동').split('{keys}');
  const openParts = tr('{keys} 열기').split('{keys}');

  let dialog: HTMLDialogElement | undefined = $state();
  let q = $state('');
  let results = $state<SearchResult[]>([]);
  let total = $state(0);
  let busy = $state(false);
  let error = $state('');
  let active = $state(0);

  const trimmed = $derived(q.normalize('NFC').trim());
  // Rows the arrow keys move through: results plus "see all", or the jump list when the box is empty.
  const rowCount = $derived(trimmed ? results.length + 1 : JUMPS.length);

  $effect(() => {
    if (dialog && !dialog.open) dialog.showModal();
  });

  $effect(() => {
    const text = trimmed;
    active = 0;
    error = '';
    if (!text) {
      results = [];
      total = 0;
      busy = false;
      return;
    }
    busy = true;
    const ctl = new AbortController();
    const timer = setTimeout(() => {
      api.search({ q: text, limit: LIMIT }, ctl.signal).then(
        (res) => {
          results = res.results;
          total = res.total;
          busy = false;
        },
        (e) => {
          if (ctl.signal.aborted) return;
          error = errorText(e);
          busy = false;
        },
      );
    }, 160);
    return () => {
      clearTimeout(timer);
      ctl.abort();
    };
  });

  function close(): void {
    palette.open = false;
  }

  function open(href: string): void {
    close();
    navigate(href);
  }

  function choose(i: number): void {
    if (!trimmed) {
      const jump = JUMPS[i];
      if (jump) open(jump.href);
    } else if (i < results.length) {
      open(itemHref(results[i].item));
    } else {
      open(`/search?q=${encodeURIComponent(trimmed)}`);
    }
  }

  function onkeydown(e: KeyboardEvent): void {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      active = (active + 1) % rowCount;
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      active = (active - 1 + rowCount) % rowCount;
    } else if (e.key === 'Enter') {
      e.preventDefault();
      choose(active);
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
<dialog
  class="dialog palette"
  bind:this={dialog}
  onclose={close}
  onclick={(e) => {
    if (e.target === dialog) dialog?.close();
  }}
  aria-label={tr('빠른 검색')}
>
  <div class="box">
    <Icon name="search" />
    <!-- svelte-ignore a11y_autofocus -->
    <input
      bind:value={q}
      {onkeydown}
      placeholder={tr('일지, 문서, 태스크 검색…')}
      aria-label={tr('검색어')}
      autocomplete="off"
      spellcheck="false"
      autofocus
    />
    {#if busy}<span class="faint small">{tr('찾는 중…')}</span>{/if}
    <kbd>Esc</kbd>
  </div>

  <!-- Links inside close the palette; the global link handler does the navigation. -->
  <div
    class="list"
    role="presentation"
    onclick={(e) => {
      if ((e.target as Element).closest('a')) close();
    }}
  >
    {#if error}
      <p class="msg err" role="alert">{error}</p>
    {:else if !trimmed}
      <p class="group">{tr('바로 가기')}</p>
      {#each JUMPS as j, i (j.href)}
        <a class="jump" class:active={i === active} href={j.href}>{j.label}</a>
      {/each}
    {:else}
      {#each results as r, i (r.item.id)}
        <SearchResultRow result={r} active={i === active} compact />
      {/each}
      {#if !busy && results.length === 0}
        <p class="msg">{tr('‘{q}’ 에 맞는 항목이 없습니다. 글자 그대로만 찾으므로 띄어쓰기를 바꿔 보세요.', { q: trimmed })}</p>
      {/if}
      <a class="jump all" class:active={active === results.length} href={`/search?q=${encodeURIComponent(trimmed)}`}>
        {total > results.length ? tr('전체 결과 {n}개 보기', { n: total }) : tr('검색 화면에서 필터로 좁히기')}
      </a>
    {/if}
  </div>
  <div class="foot faint">
    <span>{moveParts[0]}<kbd>↑</kbd> <kbd>↓</kbd>{moveParts[1] ?? ''}</span>
    <span>{openParts[0]}<kbd>Enter</kbd>{openParts[1] ?? ''}</span>
  </div>
</dialog>

<style>
  .palette {
    width: min(640px, calc(100vw - 32px));
    margin-top: 12vh;
  }
  .box {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 14px;
    border-bottom: 1px solid var(--border);
    color: var(--text-3);
  }
  input {
    flex: 1;
    min-width: 0;
    height: 28px;
    border: 0;
    outline: 0;
    background: transparent;
    color: var(--text);
    font-size: 15px;
  }
  .list {
    max-height: min(56vh, 460px);
    padding: 6px;
    overflow: auto;
  }
  .group {
    padding: 4px 10px;
    font-size: 11.5px;
    font-weight: 700;
    color: var(--text-3);
  }
  .jump {
    display: block;
    padding: 6px 10px;
    border-radius: var(--radius-sm);
    color: var(--text);
    font-size: 13.5px;
    text-decoration: none;
  }
  .jump:hover,
  .jump.active {
    background: var(--surface-2);
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .jump.all {
    margin-top: 4px;
    color: var(--accent);
  }
  .msg {
    padding: 10px;
    color: var(--text-2);
    font-size: 13px;
  }
  .msg.err {
    color: var(--fail);
  }
  .small {
    font-size: 12px;
  }
  .foot {
    display: flex;
    gap: 14px;
    padding: 6px 14px;
    border-top: 1px solid var(--border);
    font-size: 11.5px;
  }
</style>
