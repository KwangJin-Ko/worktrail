<script lang="ts">
  import { APP_NAME } from '../lib/brand';
  // 일지 (home): one day of entries, with day navigation and a month strip.
  import { ApiError, api } from '../lib/api';
  import type { Item, JournalDay, JournalDaySummary } from '../lib/types';
  import {
    fmtDateLong, fmtMinutes, fromWall, isDateStr, journalDateOf, monthRange, parseDateStr, toIsoUtc,
  } from '../lib/time';
  import { isKorean, tr } from '../lib/i18n';
  import { navigate, router } from '../lib/router.svelte';
  import { dayBoundaryHour, toast, toastError, tz } from '../lib/stores.svelte';
  import EditorPane from '../components/EditorPane.svelte';
  import MarkdownView from '../components/MarkdownView.svelte';
  import { editorPrefs } from '../lib/editor-mode.svelte';
  import EntryCard from '../components/EntryCard.svelte';
  import Icon from '../components/Icon.svelte';
  import MonthStrip from '../components/MonthStrip.svelte';
  import ProjectChip from '../components/ProjectChip.svelte';
  import PropertiesPanel from '../components/PropertiesPanel.svelte';
  import RevisionsDialog from '../components/RevisionsDialog.svelte';
  import StateBox from '../components/StateBox.svelte';

  const today = $derived(journalDateOf(Date.now(), tz(), dayBoundaryHour()));
  const param = $derived(router.route.param);
  const date = $derived(isDateStr(param) ? param : today);
  const badParam = $derived(param !== null && !isDateStr(param));
  const highlightId = $derived(router.route.query.get('item'));

  let data = $state<JournalDay | null>(null);
  let error = $state<unknown>(null);
  let loading = $state(true);
  let monthDays = $state<JournalDaySummary[]>([]);
  let monthLoading = $state(false);
  let showTrivial = $state(false);
  let propsId = $state<string | null>(null);
  let historyId = $state<string | null>(null);
  // A new hand-written card lives here until its first save; the server hears nothing before that.
  let newEntry = $state<Item | null>(null);
  // Cards are collapsed to two lines unless "모두 펼치기" is on (remembered) or a card was opened by hand.
  const EXPAND_KEY = 'worktrail.journal.expandAll';
  let expandAll = $state(readExpandAll());
  let openOverride = $state<Record<string, boolean>>({});
  let noteDraft = $state('');
  /** The day note is plain rendered text until it is clicked (a point: caret goes there) or focused. */
  let noteEditing = $state<boolean | { x: number; y: number }>(false);
  // The same Korean words name an entry's source elsewhere ('Written by hand'), so the button's
  // English is set here instead of in the dictionary.
  const WRITE_LABEL = isKorean ? '직접 작성' : 'New entry';
  const NOTE_PLACEHOLDER = tr('오늘의 계획이나 한 줄 메모 (선택)');
  function preloadNoteEditor(): void {
    if (editorPrefs.mode === 'wysiwyg') void import('../components/WysiwygEditor.svelte');
  }
  let noteSaving = $state(false);
  let reloadTick = $state(0);

  function readExpandAll(): boolean {
    try {
      return localStorage.getItem(EXPAND_KEY) === '1';
    } catch {
      return false;
    }
  }
  function setExpandAll(on: boolean): void {
    expandAll = on;
    openOverride = {};
    try {
      localStorage.setItem(EXPAND_KEY, on ? '1' : '0');
    } catch {
      /* storage unavailable */
    }
  }
  const isOpen = (id: string) => openOverride[id] ?? (expandAll || id === highlightId);

  // Another day: forget which cards were opened by hand and any card that was never saved.
  $effect(() => {
    void date;
    openOverride = {};
    newEntry = null;
    noteEditing = false;
  });

  $effect(() => {
    const d = date;
    void reloadTick;
    const ctl = new AbortController();
    loading = true;
    error = null;
    api.journalDay(d, ctl.signal).then(
      (res) => {
        data = res;
        noteDraft = res.day?.body_md ?? '';
        loading = false;
        // An entry opened from search may be a trivial one; show it.
        if (highlightId && res.entries.some((e) => e.id === highlightId && e.status === 'trivial')) showTrivial = true;
      },
      (e) => {
        if (ctl.signal.aborted) return;
        error = e;
        loading = false;
      },
    );
    return () => ctl.abort();
  });

  const monthKey = $derived(date.slice(0, 7));
  $effect(() => {
    const range = monthRange(`${monthKey}-01`);
    void reloadTick;
    const ctl = new AbortController();
    monthLoading = true;
    api.journalRange(range.from, range.to, ctl.signal).then(
      (days) => {
        monthDays = days;
        monthLoading = false;
      },
      () => {
        if (!ctl.signal.aborted) monthLoading = false;
      },
    );
    return () => ctl.abort();
  });

  $effect(() => {
    document.title = `${fmtDateLong(date)} · ${tr('일지')} · ${APP_NAME}`;
  });

  const entries = $derived(data?.date === date ? data.entries : []);
  const trivial = $derived(entries.filter((e) => e.status === 'trivial'));
  const visible = $derived(showTrivial ? entries : entries.filter((e) => e.status !== 'trivial'));
  const summary = $derived.by(() => {
    const main = entries.filter((e) => e.status !== 'trivial');
    // Same rule as the month strip (server): recorded activity, or end - start for a hand-written entry.
    const minutes = main.reduce((s, e) => {
      if (e.facts) return s + e.facts.active_minutes;
      return s + (e.start_at && e.end_at ? Math.max(0, Math.round((Date.parse(e.end_at) - Date.parse(e.start_at)) / 60000)) : 0);
    }, 0);
    const projects = [...new Set(main.map((e) => e.project).filter((p): p is string => !!p))];
    return { count: main.length, minutes, projects };
  });

  function go(d: string | null): void {
    if (d) navigate(d === today ? '/journal' : `/journal/${d}`);
  }

  let dateEl: HTMLInputElement | undefined = $state();
  function pickDate(): void {
    try {
      dateEl?.showPicker();
    } catch {
      dateEl?.focus();
    }
  }

  function updateEntry(item: Item): void {
    if (!data) return;
    if (item.kind === 'day') {
      data.day = item;
      return;
    }
    const i = data.entries.findIndex((e) => e.id === item.id);
    if (item.deleted_at || (item.local_date && item.local_date !== data.date)) {
      // Deleted, or its time was moved to another day.
      if (i >= 0) data.entries.splice(i, 1);
    } else if (i >= 0) {
      data.entries[i] = item;
    } else if (item.kind === 'entry') {
      data.entries.push(item);
    }
    data.entries.sort((a, b) => (a.start_at ?? '').localeCompare(b.start_at ?? ''));
  }

  /** Open an empty card for writing. It is created on the server by its first save (EntryCard). */
  function createEntry(): void {
    if (newEntry || !data) return;
    const p = parseDateStr(date)!;
    const start = date === today ? new Date() : fromWall({ y: p.y, m: p.m, d: p.d, h: 9, mi: 0, s: 0 }, tz());
    const now = toIsoUtc(new Date());
    newEntry = {
      id: 'new',
      kind: 'entry',
      title: '',
      body_md: '',
      parent_id: null,
      start_at: toIsoUtc(start),
      end_at: null,
      all_day: false,
      local_date: date,
      status: 'final',
      progress: null,
      project: null,
      tags: [],
      props: {},
      facts: null,
      pending_md: null,
      source: 'manual',
      source_ref: null,
      locked_fields: [],
      sort_key: null,
      work_state: null,
      work_state_at: null,
      created_at: now,
      updated_at: now,
      deleted_at: null,
    };
  }

  function reloadMonth(): void {
    const range = monthRange(`${monthKey}-01`);
    api.journalRange(range.from, range.to).then(
      (days) => (monthDays = days),
      () => {},
    );
  }

  async function saveNote(): Promise<void> {
    if (!data || noteSaving) return;
    const text = noteDraft.normalize('NFC');
    const current = data.day?.body_md ?? '';
    if (text === current) return;
    noteSaving = true;
    try {
      if (data.day) data.day = await api.patchItem(data.day.id, { body_md: text }, data.day.updated_at);
      else if (text.trim()) data.day = await createDayNote(data.date, text);
    } catch (e) {
      if (e instanceof ApiError && e.code === 'conflict' && e.current) {
        // Changed elsewhere meanwhile: keep what was typed here, and save over the newer version on the next blur.
        data.day = e.current;
        toast(tr('하루 메모가 다른 곳에서 먼저 바뀌었습니다. 입력한 내용은 그대로 두었으니 확인 후 다시 저장하세요.'), 'error');
      } else toastError(e, tr('하루 메모를 저장하지 못했습니다.'));
    } finally {
      noteSaving = false;
    }
  }

  /** One day note per date: when it already exists (made in another tab), the server answers 409 with it. */
  async function createDayNote(day: string, text: string): Promise<Item> {
    try {
      return await api.createItem({ kind: 'day', local_date: day, body_md: text });
    } catch (e) {
      if (e instanceof ApiError && e.code === 'conflict' && e.current?.kind === 'day') {
        const existing = e.current;
        // Do not drop what the other tab wrote: put this text below it.
        const merged = existing.body_md.trim() && existing.body_md.trim() !== text.trim() ? `${existing.body_md.trimEnd()}\n\n${text}` : text;
        const saved = await api.patchItem(existing.id, { body_md: merged }, existing.updated_at);
        noteDraft = saved.body_md;
        return saved;
      }
      throw e;
    }
  }
  function onkeydown(e: KeyboardEvent): void {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
    const t = e.target as HTMLElement | null;
    if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName) || t.closest('dialog'))) return;
    if (e.key === 'ArrowLeft') go(data?.prev_date ?? null);
    else if (e.key === 'ArrowRight') go(data?.next_date ?? null);
    else if (e.key === 't') go(today);
    else if (e.key === 'n') {
      e.preventDefault();
      createEntry();
    }
  }
</script>

<svelte:window {onkeydown} />

<div class="view">
  <div class="view-head">
    <button class="btn icon" onclick={() => go(data?.prev_date ?? null)} disabled={!data?.prev_date} aria-label={tr('기록이 있는 이전 날')} title={tr('기록이 있는 이전 날 (←)')}>
      <Icon name="left" />
    </button>
    <div class="datebox">
      <h1 class="view-title">
        <button class="date" onclick={pickDate} title={tr('날짜 고르기')}>{fmtDateLong(date)}<Icon name="down" size={11} /></button>
      </h1>
      <!-- Only its calendar is used: the button above opens it. -->
      <input
        class="datepick"
        type="date"
        value={date}
        bind:this={dateEl}
        tabindex="-1"
        aria-hidden="true"
        onchange={(e) => {
          if (isDateStr(e.currentTarget.value)) go(e.currentTarget.value);
        }}
      />
    </div>
    <button class="btn icon" onclick={() => go(data?.next_date ?? null)} disabled={!data?.next_date} aria-label={tr('기록이 있는 다음 날')} title={tr('기록이 있는 다음 날 (→)')}>
      <Icon name="right" />
    </button>
    <button class="btn" onclick={() => go(today)} disabled={date === today} title={tr('오늘 (T)')}>{tr('오늘')}</button>
    <span class="spacer"></span>
    <button class="btn primary" onclick={createEntry} disabled={newEntry !== null || !data} title={tr('직접 쓰는 칸 추가 (N). 저장할 때 만들어집니다.')}>
      <Icon name="plus" size={14} />{WRITE_LABEL}
    </button>
  </div>

  <MonthStrip {date} {today} days={monthDays} loading={monthLoading} onmonth={(d) => go(d)} />

  <div class="view-body" class:with-panel={propsId !== null}>
    <div class="column">
      {#if badParam}
        <p class="notice">{tr('‘{param}’ 은 날짜가 아니어서 오늘 일지를 보여줍니다.', { param: param ?? '' })}</p>
      {/if}

      {#if error}
        <StateBox kind="error" title={tr('일지를 불러오지 못했습니다')} {error} onretry={() => (reloadTick += 1)} />
      {:else if loading && data?.date !== date}
        <StateBox kind="loading" title={tr('일지 불러오는 중…')} />
      {:else if data}
        <div class="summary">
          {#if summary.count > 0}
            <!-- A number in bold inside the phrase: written out per language instead of going through tr(). -->
            {#if isKorean}
              <span><strong>{summary.count}</strong>칸</span>
            {:else}
              <span><strong>{summary.count}</strong> {summary.count === 1 ? 'entry' : 'entries'}</span>
            {/if}
            <span>{tr('활동')} <strong>{fmtMinutes(summary.minutes)}</strong></span>
            {#each summary.projects as p (p)}<ProjectChip name={p} />{/each}
          {:else}
            <span class="muted">{tr('기록 없음')}</span>
          {/if}
          {#if date === today}<span class="badge">{tr('오늘')}</span>{/if}
          <span class="spacer"></span>
          {#if visible.length > 0}
            <button
              class="btn ghost small expand-all"
              aria-pressed={expandAll}
              onclick={() => setExpandAll(!expandAll)}
              title={tr('이 선택은 다음에 열 때도 유지됩니다')}
            >
              <Icon name={expandAll ? 'down' : 'right'} size={11} />{expandAll ? tr('모두 접기') : tr('모두 펼치기')}
            </button>
          {/if}
        </div>

        <div class="daynote">
          <span class="label" id="daynote-label">{tr('하루 메모')} {noteSaving ? tr('· 저장 중…') : ''}</span>
          <div class="daynote-box" role="group" aria-labelledby="daynote-label">
            {#if noteEditing}
              {#key data.date}
                <EditorPane
                  bare
                  autofocus={noteEditing}
                  value={noteDraft}
                  onchange={(v) => (noteDraft = v)}
                  onblur={saveNote}
                  onsave={saveNote}
                  ariaLabel={tr('하루 메모')}
                  placeholder={NOTE_PLACEHOLDER}
                />
              {/key}
            {:else}
              <!-- Shown as text until it is touched, so reading a day does not load the editor. -->
              <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_static_element_interactions -->
              <div
                class="daynote-read"
                tabindex="0"
                onpointerenter={preloadNoteEditor}
                onpointerdown={(e) => {
                  if (e.button !== 0 || (e.target as Element).closest('a')) return;
                  e.preventDefault();
                  noteEditing = { x: e.clientX, y: e.clientY };
                }}
                onfocus={() => (noteEditing = true)}
              >
                {#if noteDraft.trim()}
                  <MarkdownView source={noteDraft} />
                {:else}
                  <span class="faint">{NOTE_PLACEHOLDER}</span>
                {/if}
              </div>
            {/if}
          </div>
        </div>

        {#if newEntry}
          <div class="cards new-card">
            <EntryCard
              entry={newEntry}
              isNew
              open
              onupdate={(item) => {
                newEntry = null;
                openOverride[item.id] = true;
                updateEntry(item);
                reloadMonth();
              }}
              ondiscard={() => (newEntry = null)}
              onproperties={() => {}}
              onhistory={() => {}}
            />
          </div>
        {/if}

        {#if entries.length === 0}
          {#if !newEntry}
            <StateBox kind="empty" title={tr('이 날의 일지가 비어 있습니다')}>
              <span>
                {tr('Claude 앱에 기록 플러그인(worktrail-journal)을 추가해 두면, 세션에서 작업한 내용이 여기에 칸으로 자동으로 쌓입니다.')}
              </span>
              <button class="btn" onclick={createEntry}><Icon name="plus" size={14} />{WRITE_LABEL}</button>
            </StateBox>
          {/if}
        {:else}
          <div class="cards">
            {#each visible as entry (entry.id)}
              <EntryCard
                {entry}
                onupdate={updateEntry}
                onproperties={(id) => (propsId = id)}
                onhistory={(id) => (historyId = id)}
                open={isOpen(entry.id)}
                ontoggle={(on) => (openOverride[entry.id] = on)}
                highlighted={entry.id === highlightId}
              />
            {/each}
          </div>
          {#if visible.length === 0}
            <p class="muted pad">{tr('사소한 세션만 있는 날입니다.')}</p>
          {/if}
          {#if trivial.length > 0}
            <button class="btn ghost trivial-toggle" aria-expanded={showTrivial} onclick={() => (showTrivial = !showTrivial)}>
              {showTrivial ? tr('사소한 세션 {n}개 숨기기', { n: trivial.length }) : tr('사소한 세션 {n}개 보기', { n: trivial.length })}
            </button>
          {/if}
        {/if}
      {/if}
    </div>
  </div>
</div>

{#if propsId}
  <PropertiesPanel
    itemId={propsId}
    onclose={() => (propsId = null)}
    onchange={(item) => {
      updateEntry(item);
      reloadMonth();
    }}
    ondeleted={(id) => {
      if (data) data.entries = data.entries.filter((e) => e.id !== id);
      reloadMonth();
    }}
  />
{/if}

{#if historyId}
  <RevisionsDialog itemId={historyId} onclose={() => (historyId = null)} onrestored={updateEntry} />
{/if}

<style>
  .datebox {
    position: relative;
  }
  .date {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    min-width: 190px;
    height: 30px;
    padding: 0 8px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    letter-spacing: inherit;
    cursor: pointer;
  }
  .date:hover {
    background: var(--surface-2);
  }
  /* Behind the button, so that the calendar opens under it. */
  .datepick {
    position: absolute;
    inset: 0;
    z-index: -1;
    width: 100%;
    opacity: 0;
    pointer-events: none;
  }
  .column {
    max-width: 1080px;
    margin: 0 auto;
    padding: 14px 20px 60px;
  }
  /* The properties panel lies over the right of the window: the day keeps to what is left. */
  .view-body.with-panel {
    padding-right: min(var(--panel-w), 100vw);
  }
  @media (max-width: 900px) {
    .view-body.with-panel {
      padding-right: 0;
    }
  }
  .summary {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 12px;
    margin-bottom: 10px;
    font-size: 13px;
    color: var(--text-2);
  }
  .summary strong {
    color: var(--text);
  }
  .daynote {
    display: grid;
    gap: 4px;
    margin-bottom: 14px;
  }
  .daynote-box {
    min-height: 36px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }
  /* Same box as the bare editor that replaces it, so the text does not move when it is clicked. */
  .daynote-read {
    min-height: 34px;
    padding: 6px 10px;
    cursor: text;
  }
  .daynote-read,
  .daynote-read :global(.md) {
    font-size: 14px;
    line-height: 1.6;
  }
  .daynote-box:focus-within {
    border-color: var(--accent);
    background: var(--surface);
  }
  .expand-all {
    color: var(--text-2);
  }
  .cards {
    display: grid;
    /* A card is as wide as the column, however long its one line is. */
    grid-template-columns: minmax(0, 1fr);
    gap: 8px;
  }
  .new-card {
    margin-bottom: 8px;
  }
  .trivial-toggle {
    margin-top: 10px;
  }
  .notice {
    margin-bottom: 10px;
    padding: 6px 10px;
    border-radius: var(--radius-sm);
    background: var(--warn-soft);
    font-size: 12.5px;
  }
  .pad {
    padding: 8px 0;
  }
  .column :global(.state) {
    margin-left: 0;
  }
</style>
