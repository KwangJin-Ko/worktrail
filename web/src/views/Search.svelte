<script lang="ts">
  import { APP_NAME } from '../lib/brand';
  import { tr } from '../lib/i18n';
  // 검색: one box, filter chips, results grouped by day with highlighted snippets.
  import { tick, untrack } from 'svelte';
  import { api } from '../lib/api';
  import type { Kind, SearchResult, Source } from '../lib/types';
  import { KIND_LABEL, SOURCE_LABEL, itemHref } from '../lib/labels';
  import { EMPTY_FILTERS, filtersFromQuery, filtersToParams, filtersToQueryString, groupByDay, hasCriteria, type SearchFilters } from '../lib/search';
  import { fmtDateLong } from '../lib/time';
  import { navigate, router } from '../lib/router.svelte';
  import { loadLookups, lookups, toastError } from '../lib/stores.svelte';
  import Icon from '../components/Icon.svelte';
  import SearchResultRow from '../components/SearchResultRow.svelte';
  import StateBox from '../components/StateBox.svelte';

  const LIMIT = 50;
  const KINDS: (Kind | '')[] = ['', 'entry', 'page', 'task', 'block'];
  const SOURCES: (Source | '')[] = ['', 'claude_code', 'manual', 'claude_chat', 'import'];
  // The words around the key caps in the result count line.
  const moveParts = tr('{keys} 이동').split('{keys}');
  const openParts = tr('{keys} 열기').split('{keys}');

  let f = $state<SearchFilters>(filtersFromQuery(router.route.query));
  let results = $state<SearchResult[]>([]);
  let total = $state(0);
  let loading = $state(false);
  let loadingMore = $state(false);
  let error = $state<unknown>(null);
  let searched = $state(false);
  let retryTick = $state(0);

  $effect(() => {
    document.title = f.q.trim() ? `${f.q.trim()} · ${tr('검색')} · ${APP_NAME}` : `${tr('검색')} · ${APP_NAME}`;
  });
  $effect(() => {
    void loadLookups();
  });

  // The URL is the source of truth for back/forward and for links from the palette.
  $effect(() => {
    if (router.route.name !== 'search') return;
    const fromUrl = filtersFromQuery(router.route.query);
    // Only the URL is tracked here: typing changes `f` first and must not be reverted by the old URL.
    untrack(() => {
      if (filtersToQueryString(fromUrl) !== filtersToQueryString(f)) f = fromUrl;
    });
  });

  $effect(() => {
    const snapshot = { ...f };
    void retryTick;
    const qs = filtersToQueryString(snapshot);
    if (!hasCriteria(snapshot)) {
      results = [];
      total = 0;
      searched = false;
      loading = false;
      error = null;
      if (router.route.name === 'search' && location.search) navigate('/search', { replace: true });
      return;
    }
    loading = true;
    const ctl = new AbortController();
    const timer = setTimeout(() => {
      if (router.route.name === 'search') navigate(`/search${qs}`, { replace: true });
      api.search({ ...filtersToParams(snapshot), limit: LIMIT, offset: 0 }, ctl.signal).then(
        (res) => {
          results = res.results;
          total = res.total;
          error = null;
          searched = true;
          loading = false;
        },
        (e) => {
          if (ctl.signal.aborted) return;
          error = e;
          loading = false;
        },
      );
    }, 220);
    return () => {
      clearTimeout(timer);
      ctl.abort();
    };
  });

  async function more(): Promise<void> {
    if (loadingMore) return;
    loadingMore = true;
    try {
      const res = await api.search({ ...filtersToParams(f), limit: LIMIT, offset: results.length });
      results = [...results, ...res.results];
      total = res.total;
    } catch (e) {
      error = e;
    } finally {
      loadingMore = false;
    }
  }

  const groups = $derived(groupByDay(results));

  // Arrow keys in the search box walk the results in the order they are shown (as in the palette);
  // Enter opens the marked one. Nothing is marked until an arrow is pressed.
  const ordered = $derived(groups.flatMap((g) => g.results));
  let activeId = $state<string | null>(null);
  let listEl = $state<HTMLElement>();
  $effect(() => {
    // A new result list starts unmarked; "more" keeps the mark when its row is still there.
    if (activeId !== null && !ordered.some((r) => r.item.id === activeId)) activeId = null;
  });

  function onBoxKeydown(e: KeyboardEvent): void {
    if (e.isComposing || e.keyCode === 229 || e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      if (ordered.length === 0) return;
      e.preventDefault();
      const i = ordered.findIndex((r) => r.item.id === activeId);
      const next = e.key === 'ArrowDown' ? Math.min(ordered.length - 1, i + 1) : i <= 0 ? -1 : i - 1;
      activeId = next < 0 ? null : ordered[next].item.id;
      void tick().then(() => listEl?.querySelector('.row-link.active')?.scrollIntoView({ block: 'nearest' }));
    } else if (e.key === 'Enter') {
      const hit = ordered.find((r) => r.item.id === activeId);
      if (!hit) return;
      e.preventDefault();
      navigate(itemHref(hit.item));
    } else if (e.key === 'Escape' && activeId !== null) {
      e.preventDefault();
      activeId = null;
    }
  }
  /** Put a result on the board (대기). The row then shows its state mark instead of the button. */
  let boarding = $state<string | null>(null);
  async function toBoard(r: SearchResult): Promise<void> {
    if (boarding) return;
    boarding = r.item.id;
    try {
      const saved = await api.patchItem(r.item.id, { work_state: 'todo' });
      r.item.work_state = saved.work_state;
      r.item.work_state_at = saved.work_state_at;
      r.item.updated_at = saved.updated_at;
    } catch (e) {
      toastError(e, tr('보드에 올리지 못했습니다.'));
    } finally {
      boarding = null;
    }
  }

  const activeFilters = $derived(
    (['kind', 'source', 'tag', 'project', 'from', 'to'] as const).filter((k) => f[k] !== '').length,
  );

  function clearFilters(): void {
    f = { ...EMPTY_FILTERS, q: f.q };
  }

  function focusBox(node: HTMLInputElement): void {
    node.focus();
  }
</script>

<div class="view">
  <div class="view-head">
    <h1 class="view-title">{tr('검색')}</h1>
    <label class="box">
      <Icon name="search" />
      <input
        bind:value={f.q}
        onkeydown={onBoxKeydown}
        placeholder={tr('일지, 문서, 태스크, 시간 블록에서 찾기')}
        aria-label={tr('검색어')}
        autocomplete="off"
        spellcheck="false"
        use:focusBox
      />
      {#if f.q}
        <button class="btn ghost icon small" onclick={() => (f.q = '')} aria-label={tr('검색어 지우기')}><Icon name="close" size={12} /></button>
      {/if}
    </label>
  </div>

  <div class="filters" role="group" aria-label={tr('필터')}>
    <div class="frow">
      <span class="label">{tr('종류')}</span>
      <div class="chips">
        {#each KINDS as k (k)}
          <button class="fchip" aria-pressed={f.kind === k} onclick={() => (f.kind = k)}>{k === '' ? tr('전체') : KIND_LABEL[k]}</button>
        {/each}
      </div>
      <span class="label gap">{tr('출처')}</span>
      <div class="chips">
        {#each SOURCES as s (s)}
          <button class="fchip" aria-pressed={f.source === s} onclick={() => (f.source = s)}>{s === '' ? tr('전체') : SOURCE_LABEL[s]}</button>
        {/each}
      </div>
    </div>
    <div class="frow">
      <label class="inline">
        <span class="label">{tr('태그')}</span>
        <select class="select" bind:value={f.tag}>
          <option value="">{tr('전체')}</option>
          {#each lookups.tags as t (t.id)}<option value={t.name}>{t.name} ({t.count})</option>{/each}
          {#if f.tag && !lookups.tags.some((t) => t.name === f.tag)}<option value={f.tag}>{f.tag}</option>{/if}
        </select>
      </label>
      <label class="inline">
        <span class="label">{tr('프로젝트')}</span>
        <select class="select" bind:value={f.project}>
          <option value="">{tr('전체')}</option>
          {#each lookups.projects as p (p.name)}<option value={p.name}>{p.name} ({p.count})</option>{/each}
          {#if f.project && !lookups.projects.some((p) => p.name === f.project)}<option value={f.project}>{f.project}</option>{/if}
        </select>
      </label>
      <label class="inline">
        <span class="label">{tr('기간')}</span>
        <input class="input date" type="date" bind:value={f.from} aria-label={tr('시작 날짜')} max={f.to || undefined} />
        <span class="faint">–</span>
        <input class="input date" type="date" bind:value={f.to} aria-label={tr('끝 날짜')} min={f.from || undefined} />
      </label>
      {#if activeFilters > 0}
        <button class="btn ghost small" onclick={clearFilters}>{tr('필터 {n}개 지우기', { n: activeFilters })}</button>
      {/if}
    </div>
  </div>

  <div class="view-body">
    <div class="column" bind:this={listEl}>
      {#if error}
        <StateBox kind="error" title={tr('검색하지 못했습니다')} {error} onretry={() => (retryTick += 1)} />
      {:else if !hasCriteria(f)}
        <StateBox kind="empty" title={tr('무엇을 찾을까요?')}>
          <!-- Fixed text with its own <code>/<kbd> marks and no values in it, so {@html} is safe. -->
          <span>{@html tr('글자 그대로 찾습니다. 한글 두 글자(<code>회의</code>)도, 코드 이름(<code>handle_login</code>, <code>auth.rs</code>)도 됩니다.')}</span>
          <span>{@html tr('검색어 없이 필터만 고르면 최근 순으로 나열합니다. 어디서나 <kbd>Ctrl</kbd> <kbd>K</kbd> 로 빠른 검색을 열 수 있습니다.')}</span>
        </StateBox>
      {:else if loading && !searched}
        <StateBox kind="loading" title={tr('찾는 중…')} />
      {:else if searched && results.length === 0}
        <StateBox kind="empty" title={tr('맞는 항목이 없습니다')}>
          <span>{tr('‘간트차트’ 와 ‘간트 차트’ 는 다른 글자로 봅니다. 띄어쓰기를 바꾸거나 더 짧은 낱말로 찾아 보세요.')}</span>
          {#if activeFilters > 0}<button class="btn small" onclick={clearFilters}>{tr('필터 지우고 다시 찾기')}</button>{/if}
        </StateBox>
      {:else}
        {@const countParts = (results.length < total ? tr('결과 {n}개 중 {m}개 표시', { m: results.length }) : tr('결과 {n}개')).split('{n}')}
        <p class="count" aria-live="polite" class:dim={loading}>
          {countParts[0]}<strong>{total}</strong>{countParts[1] ?? ''}
          <span class="keys faint">{moveParts[0]}<kbd>↑</kbd> <kbd>↓</kbd>{moveParts[1] ?? ''} · {openParts[0]}<kbd>Enter</kbd>{openParts[1] ?? ''}</span>
        </p>
        {#each groups as g (g.date)}
          <section class="day">
            <h2><a href={`/journal/${g.date}`}>{fmtDateLong(g.date)}</a> <span class="faint">{g.results.length}</span></h2>
            {#each g.results as r (r.item.id)}
              <div class="hit">
                <SearchResultRow result={r} active={r.item.id === activeId} />
                {#if !r.item.work_state && r.item.kind !== 'day'}
                  <button class="btn small to-board" onclick={() => toBoard(r)} disabled={boarding === r.item.id} title={tr('진행 상태를 ‘대기’ 로 두어 보드에 올립니다')}>
                    <Icon name="board" size={12} />{tr('보드에 올리기')}
                  </button>
                {/if}
              </div>
            {/each}
          </section>
        {/each}
        {#if results.length < total}
          <button class="btn more" onclick={more} disabled={loadingMore}>{loadingMore ? tr('불러오는 중…') : tr('더 보기 ({n}개 남음)', { n: total - results.length })}</button>
        {/if}
      {/if}
    </div>
  </div>
</div>

<style>
  .box {
    flex: 1;
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 640px;
    height: 32px;
    padding: 0 6px 0 10px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--bg);
    color: var(--text-3);
  }
  .box:focus-within {
    outline: 2px solid var(--focus);
    outline-offset: -1px;
  }
  .box input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: 0;
    background: transparent;
    color: var(--text);
    font-size: 14px;
  }
  .filters {
    display: grid;
    gap: 6px;
    padding: 8px 20px;
    border-bottom: 1px solid var(--border);
    background: var(--surface);
  }
  .frow {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 10px;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .gap {
    margin-left: 10px;
  }
  .fchip {
    height: 24px;
    padding: 0 9px;
    border: 1px solid var(--border);
    border-radius: 12px;
    background: transparent;
    color: var(--text-2);
    font-size: 12.5px;
    cursor: pointer;
  }
  .fchip:hover {
    border-color: var(--border-strong);
    color: var(--text);
  }
  .fchip[aria-pressed="true"] {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
    font-weight: 600;
  }
  .inline {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .inline .select {
    width: auto;
    min-width: 120px;
    min-height: 26px;
    padding: 2px 6px;
  }
  .date {
    width: 132px;
    min-height: 26px;
    padding: 2px 6px;
  }
  .column {
    max-width: 900px;
    margin: 0 auto;
    padding: 12px 20px 60px;
  }
  .column :global(.state) {
    margin-left: 0;
  }
  .count {
    margin-bottom: 8px;
    font-size: 12.5px;
    color: var(--text-2);
  }
  .count.dim {
    opacity: 0.6;
  }
  .keys {
    margin-left: 10px;
    font-size: 11.5px;
  }
  .day {
    margin-bottom: 14px;
  }
  .hit {
    position: relative;
  }
  .hit :global(.row-link) {
    min-height: 38px;
  }
  /* Shown while the row is pointed at or the button has focus, over the right end of the row. */
  .to-board {
    position: absolute;
    right: 8px;
    bottom: 6px;
    opacity: 0;
    color: var(--text-2);
  }
  .hit:hover .to-board,
  .to-board:focus-visible {
    opacity: 1;
  }
  @media (hover: none) {
    .to-board {
      position: static;
      opacity: 1;
      margin: 0 0 6px 78px;
    }
  }
  .day h2 {
    display: flex;
    align-items: baseline;
    gap: 8px;
    margin-bottom: 2px;
    padding: 0 10px 4px;
    border-bottom: 1px solid var(--border);
    font-size: 12.5px;
  }
  .day h2 a {
    color: var(--text-2);
    text-decoration: none;
  }
  .day h2 a:hover {
    color: var(--accent);
    text-decoration: underline;
  }
  .more {
    margin-top: 4px;
  }
</style>
