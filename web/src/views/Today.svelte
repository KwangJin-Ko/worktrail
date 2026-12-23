<script lang="ts">
  // 오늘 (first screen): what needs a look now. Overdue work, work under way, the open check boxes
  // of the documents, and what was recorded today. Everything here lives elsewhere; this screen
  // gathers it, and lets the owner tick, move and re-date it on the spot.
  import { ApiError, api } from '../lib/api';
  import { APP_NAME } from '../lib/brand';
  import { plainInline } from '../lib/entry-summary';
  import { tr } from '../lib/i18n';
  import { KIND_LABEL, WORK_STATE_LABEL, codeOf, itemHref } from '../lib/labels';
  import { dayBoundaryHour, toast, toastError, tz } from '../lib/stores.svelte';
  import { daysUntil, fmtDateLong, fmtDateShort, fmtDayRange, fmtMinutes, fmtTimeRange, fromWall, journalDateOf, parseDateStr, toIsoUtc, toWall, wallDateStr } from '../lib/time';
  import type { ItemLite, JournalDay, OpenCheck, TodayData, TodoGroup, WorkState } from '../lib/types';
  import Icon from '../components/Icon.svelte';
  import MarkdownView from '../components/MarkdownView.svelte';
  import ProjectChip from '../components/ProjectChip.svelte';
  import StateBox from '../components/StateBox.svelte';
  import TitleText from '../components/TitleText.svelte';
  import WorkStateControl from '../components/WorkStateControl.svelte';

  /** Boxes shown per document before "more". */
  const FIRST = 4;
  const REFRESH_MS = 60_000;

  let data = $state<TodayData | null>(null);
  let journal = $state<JournalDay | null>(null);
  /** The last day with entries, shown while today has none. */
  let last = $state<JournalDay | null>(null);
  let error = $state<unknown>(null);
  let now = $state(Date.now());
  let opened = $state<Record<string, boolean>>({});
  // Boxes ticked here stay in sight, struck through, so that a slip can be taken back at once.
  let ticked = $state<Record<string, boolean>>({});
  let busy = $state<Record<string, boolean>>({});

  const today = $derived(journalDateOf(now, tz(), dayBoundaryHour()));

  let running: Promise<void> | null = null;
  function load(): Promise<void> {
    running ??= (async () => {
      try {
        now = Date.now();
        const [t, j] = await Promise.all([api.today(), api.journalDay('today')]);
        const before = j.entries.some(shown) || !j.prev_date ? null : await api.journalDay(j.prev_date);
        data = withTicked(t);
        journal = j;
        last = before;
        error = null;
      } catch (e) {
        // What is on screen stays; only a first load has nothing else to show.
        if (!data) error = e;
      } finally {
        running = null;
      }
    })();
    return running;
  }
  /** A reload brings the list without the boxes ticked a moment ago: those keep their place. */
  function withTicked(next: TodayData): TodayData {
    if (!data || Object.keys(ticked).length === 0) return next;
    const todos = next.todos.slice();
    data.todos.forEach((old, at) => {
      const keep = old.open.filter((o) => ticked[keyOf(old, o)]);
      if (keep.length === 0) return;
      const i = todos.findIndex((g) => g.item.id === old.item.id);
      if (i < 0) todos.splice(Math.min(at, todos.length), 0, { ...old, open: keep });
      else {
        const there = new Set(todos[i].open.map((o) => keyOf(todos[i], o)));
        const open = [...todos[i].open, ...keep.filter((o) => !there.has(keyOf(old, o)))].sort((a, b) => a.line - b.line);
        todos[i] = { ...todos[i], open };
      }
    });
    return { ...next, todos };
  }

  $effect(() => {
    void load();
    const look = (): void => {
      if (document.visibilityState === 'visible') void load();
    };
    const timer = setInterval(look, REFRESH_MS);
    document.addEventListener('visibilitychange', look);
    window.addEventListener('focus', look);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', look);
      window.removeEventListener('focus', look);
    };
  });
  $effect(() => {
    document.title = `${tr('오늘')} · ${APP_NAME}`;
  });

  const shown = (e: { status: string | null }): boolean => e.status !== 'trivial';
  const day = $derived(journal?.entries.some(shown) ? journal : last);
  const dayIsToday = $derived(day !== null && day === journal);
  const entries = $derived(day ? day.entries.filter(shown) : []);
  const minutes = $derived(entries.reduce((n, e) => n + (e.facts?.active_minutes ?? 0), 0));
  const left = $derived(data ? data.todos.reduce((n, g) => n + g.open.filter((o) => !ticked[keyOf(g, o)]).length, 0) : 0);
  const note = $derived(journal?.day?.body_md.trim() ?? '');

  function keyOf(g: TodoGroup, o: OpenCheck): string {
    return `${g.item.id}:${o.line}:${o.text}`;
  }
  const titleOf = (i: ItemLite): string =>
    i.title || (i.kind === 'day' && i.local_date ? tr('{date} 하루 메모', { date: i.local_date }) : tr('(제목 없는 {kind})', { kind: KIND_LABEL[i.kind].toLowerCase() }));

  async function tick(g: TodoGroup, o: OpenCheck, on: boolean): Promise<void> {
    const key = keyOf(g, o);
    if (busy[key]) return;
    busy[key] = true;
    ticked[key] = on;
    try {
      await api.checkItem(g.item.id, { line: o.line, text: o.text, checked: on });
    } catch (e) {
      ticked[key] = !on;
      if (e instanceof ApiError && e.code === 'conflict') {
        toast(tr('그 할 일이 문서에서 바뀌었습니다. 목록을 새로 불러왔습니다.'), 'error');
        void load();
      } else toastError(e, tr('체크를 저장하지 못했습니다.'));
    } finally {
      busy[key] = false;
    }
  }

  async function setState(item: ItemLite, work_state: WorkState | null): Promise<void> {
    const before = item.work_state;
    try {
      await api.patchItem(item.id, { work_state });
      await load();
      const name = plainInline(titleOf(item));
      toast(
        work_state ? tr('‘{name}’: {state}', { name, state: WORK_STATE_LABEL[work_state] }) : tr('‘{name}’ 을(를) 보드에서 내렸습니다.', { name }),
        'info',
        5000,
        { label: tr('되돌리기'), run: () => void api.patchItem(item.id, { work_state: before }).then(load, (e) => toastError(e, tr('되돌리지 못했습니다.'))) },
      );
    } catch (e) {
      toastError(e, tr('진행 상태를 저장하지 못했습니다.'));
    }
  }

  const endDate = (i: ItemLite): string => (i.end_at ? wallDateStr(toWall(i.end_at, tz())) : '');
  const startDate = (i: ItemLite): string => (i.start_at ? wallDateStr(toWall(i.start_at, tz())) : '');
  async function setEnd(item: ItemLite, value: string): Promise<void> {
    const d = parseDateStr(value);
    if (!d || value === endDate(item)) return;
    try {
      // The end is the last minute of its day, as in the document and the Gantt chart.
      const w = item.all_day || !item.end_at ? { h: 23, mi: 59 } : toWall(item.end_at, tz());
      await api.patchItem(item.id, { end_at: toIsoUtc(fromWall({ ...d, h: w.h, mi: w.mi, s: 0 }, tz())) });
      await load();
    } catch (e) {
      toastError(e, tr('기간을 저장하지 못했습니다.'));
    }
  }

  function dueText(i: ItemLite): string {
    if (!i.end_at) return '';
    const n = daysUntil(i.end_at, now, tz());
    if (n < 0) return tr('{n}일 지남', { n: -n });
    // (ended earlier today, at a set time)
    if (Date.parse(i.end_at) < now) return tr('오늘 지남');
    if (n === 0) return tr('오늘까지');
    return tr('{n}일 남음', { n });
  }
</script>

{#snippet row(item: ItemLite, late: boolean)}
  <li class="work">
    <a class="name" href={itemHref(item)}>
      {#if codeOf(item)}<span class="code">{codeOf(item)}</span>{/if}<TitleText text={titleOf(item)} />
    </a>
    <span class="side">
      {#if item.project}<ProjectChip name={item.project} />{/if}
      {#if item.kind === 'entry'}
        <span class="faint">{tr('일지')} {fmtDayRange(item.start_at, null, tz())}</span>
      {:else if late}
        <span class="late">{dueText(item)}</span>
        <input class="input due" type="date" value={endDate(item)} min={startDate(item) || undefined} onchange={(e) => setEnd(item, e.currentTarget.value)} aria-label={tr('종료일')} title={tr('기한 바꾸기')} />
      {:else if item.end_at}
        <span class="faint" class:soon={daysUntil(item.end_at, now, tz()) <= 2}>{fmtDayRange(null, item.end_at, tz())} · {dueText(item)}</span>
      {/if}
      <WorkStateControl value={item.work_state} allowNone={item.kind !== 'task'} onchange={(s) => setState(item, s)} />
    </span>
  </li>
{/snippet}

<div class="view">
  <div class="view-head">
    <h1 class="view-title">{tr('오늘')}</h1>
    <span class="muted">{fmtDateLong(today)}</span>
    <span class="spacer"></span>
    {#if data && data.waiting.todo + data.waiting.planning > 0}
      <a class="btn ghost" href="/board"><Icon name="board" size={14} />{tr('대기 {todo} · 기획 {planning}', { todo: data.waiting.todo, planning: data.waiting.planning })}</a>
    {/if}
  </div>

  <div class="view-body">
    {#if error}
      <StateBox kind="error" title={tr('오늘 화면을 불러오지 못했습니다')} {error} onretry={load} />
    {:else if !data}
      <StateBox kind="loading" />
    {:else}
      <div class="cols">
        <div class="col">
          {#if data.overdue.length > 0}
            <section class="box" aria-labelledby="t-late">
              <h2 id="t-late" class="late">{tr('기한 지남')} <span class="n">{data.overdue.length}</span></h2>
              <ul>{#each data.overdue as item (item.id)}{@render row(item, true)}{/each}</ul>
            </section>
          {/if}

          <section class="box" aria-labelledby="t-doing">
            <h2 id="t-doing">{tr('진행 중')} <span class="n">{data.doing.length}</span></h2>
            {#if data.doing.length > 0}
              <ul>{#each data.doing as item (item.id)}{@render row(item, false)}{/each}</ul>
            {:else}
              <p class="none faint">{tr('진행 중인 일이 없습니다. 문서나 일지의 진행 상태를 ‘진행 중’으로 바꾸면 여기에 나옵니다.')}</p>
            {/if}
          </section>

          <section class="box" aria-labelledby="t-todo">
            <h2 id="t-todo">{tr('문서 속 할 일')} <span class="n">{left}</span></h2>
            {#each data.todos as g (g.item.id)}
              {@const all = opened[g.item.id] || g.open.length <= FIRST + 1}
              <div class="group">
                <a class="doc" href={itemHref(g.item)}>
                  {#if codeOf(g.item)}<span class="code">{codeOf(g.item)}</span>{/if}<TitleText text={titleOf(g.item)} />
                </a>
                <ul>
                  {#each all ? g.open : g.open.slice(0, FIRST) as o (keyOf(g, o))}
                    {@const on = !!ticked[keyOf(g, o)]}
                    <li class="todo" style:padding-left={`${Math.min(o.depth, 4) * 18}px`}>
                      <label class:on>
                        <input type="checkbox" checked={on} onchange={(e) => tick(g, o, e.currentTarget.checked)} />
                        <span>{plainInline(o.text)}</span>
                      </label>
                    </li>
                  {/each}
                </ul>
                {#if !all}
                  <button class="btn ghost small more" onclick={() => (opened[g.item.id] = true)}>{tr('{n}개 더 보기', { n: g.open.length - FIRST })}</button>
                {/if}
              </div>
            {:else}
              <p class="none faint">{tr('남은 할 일이 없습니다. 문서에 [ ] 를 쓰면 체크박스가 되고, 끝내지 않은 것이 여기에 모입니다.')}</p>
            {/each}
          </section>
        </div>

        <div class="col">
          <section class="box" aria-labelledby="t-journal">
            <h2 id="t-journal">
              {dayIsToday || !day ? tr('오늘 일지') : tr('지난 일지 · {date}', { date: fmtDateShort(day.date) })}
              <span class="n">{entries.length}</span>
              <span class="spacer"></span>
              {#if minutes > 0}<span class="time faint">{tr('활동 {time}', { time: fmtMinutes(minutes) })}</span>{/if}
            </h2>
            {#if !dayIsToday}<p class="none faint">{tr('오늘 기록은 아직 없습니다.')}</p>{/if}
            <ul>
              {#each entries as e (e.id)}
                <li>
                  <a class="entry" href={itemHref(e)}>
                    <span class="when mono faint">{fmtTimeRange(e.start_at, e.end_at, tz())}{#if e.project}{' · '}{e.project}{/if}</span>
                    <span class="what"><TitleText text={e.title || tr('(제목 없음)')} /></span>
                  </a>
                </li>
              {/each}
            </ul>
          </section>

          <section class="box" aria-labelledby="t-note">
            <h2 id="t-note">{tr('하루 메모')}<span class="spacer"></span><a class="btn ghost small" href="/journal"><Icon name="edit" size={12} />{note ? tr('편집') : tr('쓰기')}</a></h2>
            {#if note}<div class="note"><MarkdownView source={note} /></div>{:else}<p class="none faint">{tr('오늘의 계획이나 한 줄 메모 (선택)')}</p>{/if}
          </section>
        </div>
      </div>
    {/if}
  </div>
</div>

<style>
  .cols {
    display: grid;
    grid-template-columns: minmax(0, 1.7fr) minmax(260px, 1fr);
    align-items: start;
    gap: 14px;
    max-width: 1240px;
    margin: 0 auto;
    padding: 14px 20px 60px;
  }
  .col {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
  }
  .box {
    padding: 10px 14px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  h2 {
    display: flex;
    align-items: center;
    gap: 6px;
    min-height: 26px;
    margin: 0 0 4px;
    font-size: 14px;
  }
  .n {
    color: var(--text-3);
    font-weight: 500;
  }
  .time {
    font-size: 12.5px;
    font-weight: 400;
  }
  .late {
    color: var(--fail);
  }
  .soon {
    color: var(--warn);
    font-weight: 600;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .none {
    margin: 2px 0 4px;
    font-size: 13px;
  }
  .work {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 12px;
    padding: 7px 0;
    border-top: 1px solid var(--border);
  }
  .work:first-child {
    border-top: 0;
  }
  .name {
    flex: 1 1 200px;
    min-width: 0;
    color: var(--text);
    font-weight: 600;
    text-decoration: none;
    overflow-wrap: anywhere;
  }
  .name:hover,
  .doc:hover,
  .entry:hover .what {
    text-decoration: underline;
    text-underline-offset: 3px;
  }
  .side {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 10px;
    font-size: 12.5px;
  }
  a.btn {
    text-decoration: none;
  }
  .due {
    width: 128px;
    height: 24px;
    padding: 0 6px;
    font-size: 12px;
  }
  .group {
    padding: 8px 0;
    border-top: 1px solid var(--border);
  }
  h2 + .group {
    border-top: 0;
  }
  .doc {
    display: inline-block;
    margin-bottom: 2px;
    color: var(--text-2);
    font-size: 12.5px;
    font-weight: 600;
    text-decoration: none;
  }
  .todo label {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 4px 6px;
    border-radius: var(--radius-sm);
    line-height: 1.5;
    cursor: pointer;
  }
  .todo label:hover {
    background: var(--surface-2);
  }
  .todo input {
    flex: none;
    width: 15px;
    height: 15px;
    margin: 3px 0 0;
    accent-color: var(--accent);
  }
  .todo .on span {
    color: var(--text-3);
    text-decoration: line-through;
  }
  .more {
    margin-left: 2px;
    color: var(--text-2);
  }
  .entry {
    display: grid;
    gap: 1px;
    padding: 7px 0;
    color: var(--text);
    text-decoration: none;
  }
  li + li .entry {
    border-top: 1px solid var(--border);
  }
  .when {
    font-size: 12px;
  }
  .what {
    line-height: 1.45;
    overflow-wrap: anywhere;
  }
  .note {
    font-size: 14px;
  }
  @media (max-width: 1000px) {
    .cols {
      grid-template-columns: minmax(0, 1fr);
      padding: 12px 12px 48px;
    }
  }
  @media (pointer: coarse) {
    .todo label {
      padding: 8px 6px;
    }
  }
</style>
