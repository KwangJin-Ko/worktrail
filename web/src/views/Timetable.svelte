<script lang="ts">
  import TitleText from '../components/TitleText.svelte';
  import { APP_NAME } from '../lib/brand';
  // 타임테이블: day/week time grid. Planned blocks are created by drag-select and can be moved and
  // resized; recorded session spans are drawn beside them as "실제" and cannot be dragged.
  // Loaded as its own chunk (dynamic import in App.svelte).
  import { Calendar, Interaction, TimeGrid } from '@event-calendar/core';
  import { api, errorText } from '../lib/api';
  import type { Item, TimelineEvent } from '../lib/types';
  import { floatingToInstant, fmtDateLong, fmtMinutes, fmtMonthDay, fmtTime, fmtTimeRange, fromWall, isDateStr, toIsoUtc, toWall, wallDateStr } from '../lib/time';
  import { isKorean, tr } from '../lib/i18n';
  import { SLOT_HEIGHT, boxHeight, drawnBox, eventFit, eventSize, joinCloseSpans } from '../lib/event-fit';
  import { router } from '../lib/router.svelte';
  import { toast, toastError, tz } from '../lib/stores.svelte';
  import Icon from '../components/Icon.svelte';
  import PropertiesPanel from '../components/PropertiesPanel.svelte';

  type ViewName = 'timeGridDay' | 'timeGridWeek';
  type CalOptions = Calendar.Options;
  interface Extended {
    item_id: string;
    kind: TimelineEvent['kind'];
    actual: boolean;
    project: string | null;
    /**
     * Recorded boxes only: the real "HH:mm–HH:mm" and start "HH:mm". Their box may be taller than
     * the span is long (minimum height) and may stand for several spans, so the label cannot come
     * from the box.
     */
    range: string | null;
    at: string | null;
    /** Recorded boxes that stand for more than one span: " · 2구간 18분". */
    joined: string;
  }

  const VIEW_KEY = 'worktrail.timetable.view';
  const pad2 = (n: number) => String(n).padStart(2, '0');
  const hm = (d: Date) => `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
  /** CSS class for boxes that are too low for the normal three rows. */
  function sizeClassName(startMs: number, endMs: number): string {
    const size = eventSize(startMs, endMs);
    return size === 'full' ? '' : `ws-${size}`;
  }
  const zone = tz();

  function readView(): ViewName {
    try {
      const v = localStorage.getItem(VIEW_KEY);
      if (v === 'timeGridDay' || v === 'timeGridWeek') return v;
    } catch {
      /* storage unavailable */
    }
    return 'timeGridWeek';
  }

  // Deep links: /timetable?date=YYYY-MM-DD or ?at=<RFC3339> (from search), optional &item=<id>.
  const query = router.route.query;
  const qDate = query.get('date');
  const qAt = query.get('at');
  const initialDate = isDateStr(qDate)
    ? qDate
    : qAt && !Number.isNaN(Date.parse(qAt))
      ? wallDateStr(toWall(qAt, zone))
      : undefined;

  // bind:this yields the component instance; these are the calendar methods it exports.
  type CalApi = Pick<Calendar, 'prev' | 'next' | 'setOption' | 'unselect'>;
  let calRef = $state<unknown>();
  const cal = $derived(calRef as CalApi | undefined);
  let view = $state<ViewName>(readView());
  let range = $state<{ start: Date; end: Date } | null>(null); // floating dates in the owner zone
  let events = $state.raw<TimelineEvent[]>([]);
  let loading = $state(false);
  let error = $state<unknown>(null);
  let panelId = $state<string | null>(query.get('item'));
  let focusTitle = $state(false);
  let fetchSeq = 0;

  /**
   * Boxes for the calendar. Planned blocks are passed as they are (they are dragged and resized, so
   * their box must be their time). Recorded spans are for reading: pauses under ten minutes inside
   * one entry are bridged, and a box is at least one text line high so it can say what it is.
   */
  function toCalEvents(list: TimelineEvent[]): Calendar.EventInput[] {
    return joinCloseSpans(list, (ev) => (ev.editable ? null : ev.item_id)).map((span) => {
      const ev = span.first;
      const recorded = !ev.editable;
      const cls = ev.actual ? 'ws-actual' : ev.kind === 'entry' ? 'ws-entry' : 'ws-plan';
      const realEnd = toIsoUtc(new Date(span.endMs));
      let box = { startMs: span.startMs, endMs: span.endMs };
      if (recorded) {
        const w = toWall(span.startMs, zone);
        const midnight = fromWall({ y: w.y, m: w.m, d: w.d + 1, h: 0, mi: 0, s: 0 }, zone).getTime();
        box = drawnBox(span.startMs, span.endMs, midnight);
      }
      return {
        id: ev.event_id,
        start: box.startMs === span.startMs ? ev.start : toIsoUtc(new Date(box.startMs)),
        end: recorded ? toIsoUtc(new Date(box.endMs)) : ev.end,
        title: ev.title || (ev.kind === 'block' ? tr('(제목 없는 블록)') : tr('(제목 없는 칸)')),
        editable: ev.editable,
        startEditable: ev.editable,
        durationEditable: ev.editable,
        classNames: [cls, sizeClassName(box.startMs, box.endMs)].filter(Boolean),
        extendedProps: {
          item_id: ev.item_id,
          kind: ev.kind,
          actual: ev.actual,
          project: ev.project,
          range: recorded ? fmtTimeRange(ev.start, realEnd, zone) : null,
          at: recorded ? fmtTime(ev.start, zone) : null,
          joined: span.count > 1 ? ` · ${tr('{n}구간 {time}', { n: span.count, time: fmtMinutes(span.activeMs / 60000) })}` : '',
        } satisfies Extended,
      };
    });
  }

  async function fetchRange(): Promise<void> {
    if (!range) return;
    const seq = ++fetchSeq;
    loading = true;
    try {
      const from = toIsoUtc(floatingToInstant(range.start, zone));
      const to = toIsoUtc(floatingToInstant(range.end, zone));
      const list = await api.timeline(from, to);
      if (seq !== fetchSeq) return;
      events = list;
      error = null;
      setOptions({ events: toCalEvents(list) });
    } catch (e) {
      if (seq === fetchSeq) error = e;
    } finally {
      if (seq === fetchSeq) loading = false;
    }
  }

  async function moveBlock(info: Calendar.EventDropInfo | Calendar.EventResizeInfo): Promise<void> {
    const ext = info.event.extendedProps as unknown as Extended;
    try {
      await api.patchItem(ext.item_id, {
        start_at: toIsoUtc(floatingToInstant(info.event.start, zone)),
        end_at: toIsoUtc(floatingToInstant(info.event.end, zone)),
      });
      // Keep our copy in step so a later refetch-free redraw does not snap back.
      void fetchRange();
    } catch (e) {
      info.revert();
      toastError(e, tr('시간을 바꾸지 못했습니다.'));
    }
  }

  async function createBlock(info: Calendar.SelectInfo): Promise<void> {
    cal?.unselect();
    if (info.allDay) return;
    try {
      const created = await api.createItem({
        kind: 'block',
        title: tr('새 블록'),
        start_at: toIsoUtc(floatingToInstant(info.start, zone)),
        end_at: toIsoUtc(floatingToInstant(info.end, zone)),
      });
      focusTitle = true;
      panelId = created.id;
      await fetchRange();
    } catch (e) {
      toastError(e, tr('블록을 만들지 못했습니다.'));
    }
  }

  // The calendar diffs options by key, so the object is replaced as a whole and the callbacks keep
  // their identity (a new datesSet function would make the calendar call it again and loop).
  let options = $state.raw<CalOptions>({
    view: readView(),
    date: initialDate,
    timeZone: zone,
    locale: isKorean ? 'ko' : 'en-US',
    firstDay: 1,
    height: '100%',
    headerToolbar: { start: '', center: '', end: '' },
    allDaySlot: false,
    nowIndicator: true,
    slotDuration: '00:30:00',
    slotHeight: SLOT_HEIGHT,
    // Half an hour above the first hour line, so the top label is whole instead of cut by the header.
    scrollTime: '07:30:00',
    slotEventOverlap: false,
    editable: true,
    selectable: true,
    eventStartEditable: true,
    eventDurationEditable: true,
    dragScroll: true,
    pointer: true,
    slotLabelFormat: { hour: '2-digit', minute: '2-digit', hour12: false },
    eventTimeFormat: { hour: '2-digit', minute: '2-digit', hour12: false },
    dayHeaderFormat: { weekday: 'short', day: 'numeric' },
    events: [],
    // Plans to the left, what actually happened to the right.
    eventOrder: (a, b) => {
      const pa = (a.extendedProps as unknown as Extended).kind === 'block' ? 0 : 1;
      const pb = (b.extendedProps as unknown as Extended).kind === 'block' ? 0 : 1;
      return pa - pb || a.start.getTime() - b.start.getTime();
    },
    datesSet: (info) => {
      range = { start: info.start, end: info.end };
      void fetchRange();
    },
    select: (info) => void createBlock(info),
    eventDrop: (info) => void moveBlock(info),
    eventResize: (info) => void moveBlock(info),
    eventClick: (info) => {
      focusTitle = false;
      panelId = (info.event.extendedProps as unknown as Extended).item_id;
    },
  });

  function setOptions(patch: Partial<CalOptions>): void {
    options = { ...options, ...patch };
  }

  function setView(v: ViewName): void {
    view = v;
    setOptions({ view: v });
    try {
      localStorage.setItem(VIEW_KEY, v);
    } catch {
      /* storage unavailable */
    }
  }

  $effect(() => {
    document.title = `${tr('타임테이블')} · ${APP_NAME}`;
  });

  const fmtDay = (d: Date) => fmtMonthDay(d.getMonth() + 1, d.getDate());
  const title = $derived.by(() => {
    if (!range) return '';
    const s = range.start;
    const last = new Date(range.end.getTime() - 1);
    const sStr = wallDateStr({ y: s.getFullYear(), m: s.getMonth() + 1, d: s.getDate() });
    if (view === 'timeGridDay') return fmtDateLong(sStr);
    const sameMonth = s.getMonth() === last.getMonth();
    // "Dec 7 – 13, 2026", "Nov 30 – Dec 6, 2026"
    if (!isKorean) return `${fmtDay(s)} – ${sameMonth ? last.getDate() : fmtDay(last)}, ${s.getFullYear()}`;
    return `${s.getFullYear()}년 ${fmtDay(s)} – ${sameMonth ? `${last.getDate()}일` : fmtDay(last)}`;
  });

  const totals = $derived.by(() => {
    let plan = 0;
    let actual = 0;
    for (const ev of events) {
      const min = Math.max(0, Math.round((Date.parse(ev.end) - Date.parse(ev.start)) / 60000));
      if (ev.kind === 'block') plan += min;
      else if (ev.actual) actual += min;
    }
    return { plan: fmtMinutes(plan), actual: fmtMinutes(actual) };
  });

  function onPanelChange(item: Item): void {
    void item;
    void fetchRange();
  }

  function gotoToday(): void {
    // Without a value the calendar shows today in its own time zone.
    cal?.setOption('date', undefined);
  }

  function journalHrefOfRange(): string {
    if (!range) return '/journal';
    const s = range.start;
    return `/journal/${wallDateStr({ y: s.getFullYear(), m: s.getMonth() + 1, d: s.getDate() })}`;
  }
</script>

<div class="view">
  <div class="view-head">
    <h1 class="view-title">{tr('타임테이블')}</h1>
    <button class="btn icon" onclick={() => cal?.prev()} aria-label={view === 'timeGridDay' ? tr('이전 날') : tr('이전 주')}><Icon name="left" /></button>
    <span class="range">{title}</span>
    <button class="btn icon" onclick={() => cal?.next()} aria-label={view === 'timeGridDay' ? tr('다음 날') : tr('다음 주')}><Icon name="right" /></button>
    <button class="btn" onclick={gotoToday}>{tr('오늘')}</button>
    <div class="seg" role="group" aria-label={tr('보기')}>
      <button aria-pressed={view === 'timeGridDay'} onclick={() => setView('timeGridDay')}>{tr('일')}</button>
      <button aria-pressed={view === 'timeGridWeek'} onclick={() => setView('timeGridWeek')}>{tr('주')}</button>
    </div>
    {#if loading}<span class="faint small">{tr('불러오는 중…')}</span>{/if}
    <span class="spacer"></span>
    <span class="legend">
      <span class="key plan"></span>{tr('계획')} <strong>{totals.plan}</strong>
      <span class="key actual"></span>{tr('실제')} <strong>{totals.actual}</strong>
    </span>
    {#if view === 'timeGridDay' && range}
      <a class="btn ghost small" href={journalHrefOfRange()}>{tr('이 날 일지')}</a>
    {/if}
  </div>

  {#if error}
    <div class="err" role="alert">
      <span>{tr('시간표를 불러오지 못했습니다.')} {errorText(error)}</span>
      <button class="btn small" onclick={() => fetchRange()}>{tr('다시 시도')}</button>
    </div>
  {/if}

  <div class="cal">
    <Calendar bind:this={calRef} plugins={[TimeGrid, Interaction]} {options}>
      {#snippet eventContent({ event })}
        {@const ext = event.extendedProps as unknown as Extended}
        {@const size = eventSize(event.start.getTime(), event.end.getTime())}
        {@const time = ext.range ?? `${hm(event.start)}–${hm(event.end)}`}
        {@const what = ext.actual ? `${tr('실제')} ` : ext.kind === 'entry' ? `${tr('기록')} ` : ''}
        <div class="ev" title={`${what}${time}${ext.joined} ${event.title}${ext.project ? ` · ${ext.project}` : ''}`}>
          {#if size === 'short'}
            <div class="ev-line" class:tight={boxHeight(event.start.getTime(), event.end.getTime()) < 16}><span class="ev-time">{ext.at ?? hm(event.start)}</span> <span class="ev-title"><TitleText text={String(event.title)} /></span></div>
          {:else if size === 'full'}
            {@const room = eventFit(event.start.getTime(), event.end.getTime(), !!ext.project)}
            <div class="ev-time">
              {#if ext.actual}<span class="ev-tag">{tr('실제')}</span>{:else if ext.kind === 'entry'}<span class="ev-tag">{tr('기록')}</span>{/if}
              {time}
            </div>
            <div class="ev-title clamp" style:-webkit-line-clamp={room.lines}><TitleText text={String(event.title)} /></div>
            {#if room.project}<div class="ev-project">{ext.project}</div>{/if}
          {/if}
        </div>
      {/snippet}
    </Calendar>
  </div>
  <p class="hint faint">{tr('빈 시간대를 끌면 계획 블록이 생깁니다. 블록은 끌어서 옮기고 아래 끝을 당겨 길이를 바꿉니다. ‘실제’ 는 세션 기록이라 여기서는 옮길 수 없습니다.')}</p>
</div>

{#if panelId}
  {#key panelId}
    <PropertiesPanel
      itemId={panelId}
      {focusTitle}
      onclose={() => (panelId = null)}
      onchange={onPanelChange}
      ondeleted={() => {
        void fetchRange();
        toast(tr('시간표에서 뺐습니다.'));
      }}
    />
  {/key}
{/if}

<style>
  .range {
    min-width: 190px;
    font-size: 13.5px;
    font-weight: 600;
    text-align: center;
    /* No tabular-nums here: fixed-width digits set '11월' as '1 1월'. min-width keeps the arrows still. */
  }
  .small {
    font-size: 12px;
  }
  .legend {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 12.5px;
    color: var(--text-2);
  }
  .legend strong {
    margin-right: 8px;
    color: var(--text);
  }
  .key {
    width: 12px;
    height: 12px;
    border-radius: 2px;
  }
  .key.plan {
    border: 1px solid var(--accent);
    border-left-width: 3px;
    background: var(--accent-soft);
  }
  .key.actual {
    border: 1px solid var(--actual);
    background: var(--actual-soft);
  }
  .err {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 20px;
    background: var(--fail-soft);
    font-size: 13px;
  }
  .cal {
    flex: 1;
    min-height: 0;
    padding: 0 0 0 4px;
    background: var(--surface);
  }
  .hint {
    padding: 5px 20px;
    border-top: 1px solid var(--border);
    background: var(--surface);
    font-size: 11.5px;
  }

  /* ---- make Event Calendar follow the app theme (its colors are all CSS variables) ---- */
  .cal :global(.ec) {
    color-scheme: inherit;
    --ec-bg-color: var(--surface);
    --ec-text-color: var(--text);
    --ec-border-color: var(--border);
    --ec-color-400: var(--border-strong);
    --ec-color-300: var(--border);
    --ec-color-200: var(--surface-3);
    --ec-color-100: var(--surface-2);
    --ec-color-50: var(--surface);
    --ec-today-bg-color: color-mix(in srgb, var(--accent-soft) 45%, transparent);
    --ec-highlight-color: var(--accent-soft);
    --ec-event-bg-color: var(--accent);
    --ec-event-text-color: var(--accent-text);
    --ec-now-indicator-color: var(--fail);
    --ec-event-col-gap: 4px;
    font-size: 12.5px;
  }
  .cal :global(.ec-toolbar) {
    display: none;
  }
  .cal :global(.ec-sidebar),
  .cal :global(.ec-col-head) {
    color: var(--text-2);
    font-size: 11.5px;
    font-variant-numeric: tabular-nums;
  }
  .cal :global(.ec-event) {
    padding: 2px 5px;
    border-radius: 4px;
    box-shadow: none;
    font-size: 12px;
    line-height: 1.35;
  }
  .cal :global(.ec-event.ws-plan) {
    border: 1px solid color-mix(in srgb, var(--accent) 45%, transparent);
    border-left: 3px solid var(--accent);
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .cal :global(.ec-event.ws-actual),
  .cal :global(.ec-event.ws-entry) {
    border: 1px solid var(--actual);
    background: var(--actual-soft);
    color: var(--actual-soft-text);
    cursor: pointer;
  }
  .cal :global(.ec-event.ws-entry) {
    border-style: dashed;
  }
  /* Boxes too low for two lines: no vertical padding, the text (if any) sits on one line. */
  .cal :global(.ec-event.ws-short),
  .cal :global(.ec-event.ws-tiny) {
    padding-block: 0;
  }
  .cal :global(.ec-event.ws-tiny) {
    padding-inline: 0;
  }
  /* The hour labels scroll under the sticky header; fade them out instead of cutting them in half. */
  .cal :global(.ec-header) {
    position: sticky;
    z-index: 3;
  }
  .cal :global(.ec-header)::after {
    content: "";
    position: absolute;
    inset-inline-start: 0;
    top: 100%;
    width: var(--ec-sidebar-width);
    height: 9px;
    background: linear-gradient(var(--surface), transparent);
    pointer-events: none;
  }
  .ev {
    display: grid;
    align-content: start;
    min-width: 0;
    height: 100%;
    overflow: hidden;
  }
  .ev-time {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 11px;
    line-height: 15px;
    opacity: 0.85;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .ev-line {
    display: block;
    height: 100%;
    overflow: hidden;
    font-size: 11px;
    line-height: 1.25;
    white-space: nowrap;
    text-overflow: ellipsis;
  }
  /* A 15-minute box has 11px of room: the line is exactly the letters, nothing is cut. */
  .ev-line.tight,
  .ev-line.tight .ev-time {
    font-size: 10.5px;
    line-height: 11px;
  }
  .ev-line .ev-time,
  .ev-line .ev-title {
    display: inline;
  }
  .ev-tag {
    padding: 0 4px;
    border-radius: 3px;
    background: var(--actual);
    color: var(--surface);
    font-size: 10px;
    font-weight: 700;
    line-height: 14px;
  }
  .ev-title {
    font-weight: 600;
    overflow: hidden;
    overflow-wrap: anywhere;
  }
  .ev-title.clamp {
    display: -webkit-box;
    -webkit-box-orient: vertical;
  }
  .ev-project {
    font-size: 11px;
    line-height: 14px;
    opacity: 0.8;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
