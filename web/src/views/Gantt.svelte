<script lang="ts">
  import TitleText from '../components/TitleText.svelte';
  import { APP_NAME } from '../lib/brand';
  // 간트: SVAR Gantt (MIT edition). Loaded as its own chunk (dynamic import in App.svelte).
  // Tasks and whatever is on the status board: with dates in the chart, without dates listed beside it.
  import { Gantt, Willow, WillowDark, type IApi, type ILink, type ITask } from '@svar-ui/svelte-gantt';
  import { ApiError, api, errorText } from '../lib/api';
  import type { GanttData, GanttTask, Item, ItemInput, Link } from '../lib/types';
  import { BOARD_KIND_LABEL, TASK_STATUS_LABEL, ownCodePart } from '../lib/labels';
  import { fmtDateTime, fmtMinutes, fmtYearMonth, instantToFloating, monthLabel, yearLabel } from '../lib/time';
  import { isKorean, tr } from '../lib/i18n';
  import { daysBetween, fromChartDates, toChartDates } from '../lib/gantt-dates';
  import { router } from '../lib/router.svelte';
  import { isDark, loadLookups, lookups, toast, toastError, tz } from '../lib/stores.svelte';
  import GanttName from '../components/GanttName.svelte';
  import GanttState from '../components/GanttState.svelte';
  import Icon from '../components/Icon.svelte';
  import PropertiesPanel from '../components/PropertiesPanel.svelte';
  import StateBox from '../components/StateBox.svelte';

  const zone = tz();

  let data = $state<GanttData | null>(null);
  let error = $state<unknown>(null);
  let loading = $state(true);
  let project = $state('');
  let selectedId = $state<string | null>(router.route.query.get('task'));
  let panelId = $state<string | null>(router.route.query.get('task'));
  let focusTitle = $state(false);
  let linkError = $state('');
  let creating = $state(false);

  // What the chart was last given. Replaced only on (re)load so a drag does not reset the widget.
  let chartTasks = $state.raw<ITask[]>([]);
  let chartLinks = $state.raw<ILink[]>([]);
  let chartKey = $state(0);

  let ganttApi: IApi | undefined;
  // Chart link id -> server link, including links the owner has just drawn.
  const linkById = new Map<string | number, Link>();
  // Guards so our own corrections do not echo back to the server.
  let muted = 0;

  const scheduled = $derived(data?.tasks.filter((t) => t.start_at) ?? []);
  const unscheduled = $derived(data?.tasks.filter((t) => !t.start_at) ?? []);
  const selected = $derived(data?.tasks.find((t) => t.id === selectedId) ?? null);
  const dark = $derived(isDark());

  // How much time a cell of the timeline covers. Remembered in this browser.
  const ZOOMS = [
    { label: tr('월'), unit: 'month', cell: 96, perDay: 96 / 30.4 },
    { label: tr('주'), unit: 'week', cell: 70, perDay: 10 },
    { label: tr('일 (좁게)'), unit: 'day', cell: 22, perDay: 22 },
    { label: tr('일'), unit: 'day', cell: 34, perDay: 34 },
    { label: tr('일 (넓게)'), unit: 'day', cell: 56, perDay: 56 },
  ] as const;
  const ZOOM_KEY = 'worktrail.gantt.zoom';
  const savedZoom = Number(localStorage.getItem(ZOOM_KEY) ?? '3');
  let zoom = $state(Number.isInteger(savedZoom) && savedZoom >= 0 && savedZoom < ZOOMS.length ? savedZoom : 3);
  const level = $derived(ZOOMS[zoom]);
  function setZoom(next: number): void {
    if (next < 0 || next >= ZOOMS.length || next === zoom) return;
    zoom = next;
    try {
      localStorage.setItem(ZOOM_KEY, String(next));
    } catch {
      // not remembered
    }
    // Another scale is another scroll width: show today again.
    lastScroll = null;
    chartKey += 1;
  }
  const scales = $derived(
    level.unit === 'month'
      ? [
          { unit: 'year', step: 1, format: (d: Date) => yearLabel(d.getFullYear()) },
          { unit: 'month', step: 1, format: (d: Date) => monthLabel(d.getMonth() + 1) },
        ]
      : level.unit === 'week'
        ? [
            { unit: 'month', step: 1, format: (d: Date) => fmtYearMonth(d.getFullYear(), d.getMonth() + 1) },
            { unit: 'week', step: 1, format: (d: Date) => `${d.getMonth() + 1}/${d.getDate()}~` },
          ]
        : [
            { unit: 'month', step: 1, format: (d: Date) => fmtYearMonth(d.getFullYear(), d.getMonth() + 1) },
            { unit: 'day', step: 1, format: (d: Date) => String(d.getDate()) },
          ],
  );
  // The name column takes what a wide window can spare, so numbers and titles are not cut; in a
  // narrow window it stays small (the widget hides the chart altogether when its container is
  // 650px or less). The divider can be dragged for more.
  const nameWidth = window.innerWidth >= 1700 ? 308 : window.innerWidth >= 1360 ? 240 : window.innerWidth >= 1150 ? 190 : 168;
  // "실제" (time recorded by linked sessions) exists for tasks only: no column when nothing has any.
  const hasActual = $derived(data?.tasks.some((t) => t.actual_minutes > 0) ?? false);
  const columns = $derived([
    { id: 'text', header: tr('항목'), flexgrow: 1, width: nameWidth, sort: false, cell: GanttName },
    // English labels are longer ("Document", "In progress", "Actual time").
    { id: 'kindLabel', header: tr('종류'), width: isKorean ? 48 : 76, align: 'center' as const, sort: false },
    { id: 'statusLabel', header: tr('상태'), width: isKorean ? 72 : 98, sort: false, cell: GanttState },
    ...(hasActual ? [{ id: 'actualLabel', header: tr('실제 시간'), width: isKorean ? 72 : 92, align: 'right' as const, sort: false }] : []),
  ]);
  // Today in the owner's zone, as the chart's "floating" local date.
  const todayFloating = (() => {
    const n = instantToFloating(new Date(), zone);
    return new Date(n.getFullYear(), n.getMonth(), n.getDate());
  })();
  const highlightTime = (d: Date, unit: string) => {
    // The cell that holds today: the day itself, or the week or month it lies in.
    const since = daysBetween(d, todayFloating);
    // Only the scale the cells are made of (not the month or year written above it).
    if (unit !== level.unit) return '';
    if (unit === 'week') return since >= 0 && since < 7 ? 'ws-today' : '';
    if (unit === 'month') return d.getFullYear() === todayFloating.getFullYear() && d.getMonth() === todayFloating.getMonth() ? 'ws-today' : '';
    if (unit !== 'day') return '';
    if (since === 0) return 'ws-today';
    return d.getDay() === 0 || d.getDay() === 6 ? 'wx-weekend' : '';
  };
  // Where the owner last scrolled the chart. The widget is remounted whenever it is re-fed (and on a
  // theme change), so the position is put back afterwards; null = not scrolled yet, show today.
  let lastScroll: { left: number; top: number } | null = null;
  let placing = false;
  /** First paint: today a few days in from the left edge, whatever the range of the tasks is. */
  function placeChart(g: IApi): void {
    const start = g.getState()._scales?.start;
    const target = lastScroll ?? {
      left: start ? Math.max(0, (daysBetween(start, todayFloating) - 5) * level.perDay) : 0,
      top: 0,
    };
    placing = true;
    void g.exec('scroll-chart', target);
    placing = false;
    lastScroll = target;
    // From here on follow what the owner does.
    g.on('scroll-chart', (ev) => {
      if (ganttApi !== g || placing || !lastScroll) return;
      lastScroll = { left: ev.left ?? lastScroll.left, top: ev.top ?? lastScroll.top };
    });
  }

  /** A task's state is its status; anything else is in the chart because it is on the board. */
  function stateOf(t: GanttTask): string {
    return t.kind === 'task' ? (t.status ?? 'todo') : (t.work_state ?? '');
  }
  function stateLabel(t: GanttTask): string {
    const state = stateOf(t);
    return TASK_STATUS_LABEL[state] ?? state;
  }

  function linkId(l: Link): string {
    return `${l.dst}>${l.src}`;
  }

  function feedChart(d: GanttData): void {
    const inChart = new Set(d.tasks.filter((t) => t.start_at).map((t) => t.id));
    const codeById = new Map(d.tasks.map((t) => [t.id, t.code ?? '']));
    const byId = new Map(d.tasks.map((t) => [t.id, t]));
    const belowOf = (t: GanttTask) => (t.parent_id && inChart.has(t.parent_id) ? t.parent_id : null);
    const depthOf = (t: GanttTask): number => {
      let depth = 0;
      for (let p = belowOf(t); p && depth < 20; p = belowOf(byId.get(p)!)) depth += 1;
      return depth;
    };
    const shownCode = (t: GanttTask): string => {
      const below = belowOf(t);
      return t.code && below ? ownCodePart(t.code, codeById.get(below) ?? '') : (t.code ?? '');
    };
    // Every title starts at the same place: the number sits in a slot as wide as the widest number
    // needs (wide letters count double, up to 10 letters plus the cut mark), less the row's own indent.
    const INDENT = 20; // px per depth, as the grid indents
    const MARK = 15; // the corner drawn before a row below another, with its gap
    const lead = (depth: number): number => depth * INDENT + (depth > 0 ? MARK : 0);
    let titleAt = 0;
    for (const t of d.tasks) {
      if (!t.start_at) continue;
      const letters = [...shownCode(t)].slice(0, 11);
      if (letters.length === 0) continue;
      const width = Math.ceil(letters.reduce((n, ch) => n + (ch.charCodeAt(0) > 0x2e7f ? 11 : 6.6), 0)) + 14;
      titleAt = Math.max(titleAt, width + lead(depthOf(t)));
    }
    const slotAt = (depth: number): number => Math.max(0, titleAt - lead(depth));
    chartTasks = d.tasks
      .filter((t) => t.start_at)
      .map((t) => {
        const below = belowOf(t);
        const dates = toChartDates(t.start_at!, t.end_at, zone);
        return {
          id: t.id,
          text: t.title || tr('(제목 없음)'),
          code: t.code,
          // In the list a row below its parent shows only its own part of the number, like the document tree.
          gridCode: shownCode(t),
          codeSlot: slotAt(depthOf(t)),
          start: dates.start,
          end: dates.end,
          progress: t.progress ?? 0,
          // Parents keep their own dates on the server, so they are plain bars, not auto summaries.
          type: 'task',
          parent: below ?? 0,
          open: true,
          kindLabel: BOARD_KIND_LABEL[t.kind] ?? t.kind,
          state: stateOf(t),
          statusLabel: stateLabel(t),
          actualLabel: t.actual_minutes > 0 ? fmtMinutes(t.actual_minutes) : '–',
        } satisfies ITask;
      });
    linkById.clear();
    chartLinks = d.links
      .filter((l) => inChart.has(l.src) && inChart.has(l.dst))
      .map((l) => {
        linkById.set(linkId(l), l);
        // depends_on: src waits for dst, so the arrow runs from the end of dst to the start of src.
        return { id: linkId(l), source: l.dst, target: l.src, type: 'e2s' as const };
      });
    // A document below another is tied to it in the timeline: a line from the start of the parent's
    // bar to the start of its own. Only drawn, never saved (the tie is the document tree itself).
    const treeLinks = d.tasks
      .filter((t) => t.start_at && t.kind !== 'task' && belowOf(t))
      .map((t) => ({ id: `tree:${t.id}`, source: belowOf(t)!, target: t.id, type: 's2s' as const }));
    chartLinks = [...chartLinks, ...treeLinks];
    chartKey += 1;
  }

  async function load(): Promise<void> {
    loading = true;
    try {
      const d = await api.gantt(project || undefined);
      data = d;
      error = null;
      feedChart(d);
    } catch (e) {
      error = e;
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    void project;
    // Another project is another time range: start around today again.
    lastScroll = null;
    void load();
  });
  $effect(() => {
    void loadLookups();
    document.title = `${tr('간트')} · ${APP_NAME}`;
  });

  /** Refresh numbers without re-feeding the chart (keeps scroll and selection). */
  async function refreshQuietly(): Promise<void> {
    try {
      data = await api.gantt(project || undefined);
    } catch {
      /* the next full load will report it */
    }
  }

  async function saveDates(id: string): Promise<void> {
    const task = data?.tasks.find((t) => t.id === id);
    const fed = chartTasks.find((t) => t.id === id);
    const now = ganttApi?.getTask(id);
    if (!task || !fed || !now?.start || !now.end || !task.start_at) return;
    const patch = fromChartDates(task.start_at, task.end_at, daysBetween(fed.start!, now.start), daysBetween(fed.end!, now.end), zone);
    const progress = Math.round(now.progress ?? 0);
    const body: ItemInput = {};
    if (patch.start_at !== task.start_at) body.start_at = patch.start_at;
    if (patch.end_at !== task.end_at) body.end_at = patch.end_at;
    if (progress !== (task.progress ?? 0)) body.progress = progress;
    if (Object.keys(body).length === 0) return;
    try {
      const updated = await api.patchItem(id, body);
      // Move our baseline along with the chart so the next drag measures from here.
      task.start_at = updated.start_at;
      task.end_at = updated.end_at;
      task.progress = updated.progress;
      chartTasks = chartTasks.map((t) => (t.id === id ? { ...t, start: now.start, end: now.end, progress } : t));
    } catch (e) {
      toastError(e, tr('일정을 저장하지 못했습니다.'));
      void load();
    }
  }

  async function addLink(ev: { id?: string | number; link: Partial<ILink> }): Promise<void> {
    const source = ev.link.source;
    const target = ev.link.target;
    if (ev.id === undefined || source === undefined || target === undefined) return;
    const link: Link = { src: String(target), dst: String(source), rel: 'depends_on' };
    linkError = '';
    try {
      await api.putLink(link);
      linkById.set(ev.id, link);
      if (data && !data.links.some((l) => l.src === link.src && l.dst === link.dst)) data.links.push(link);
      if (ev.link.type && ev.link.type !== 'e2s') {
        toast(tr('의존은 "선행이 끝나야 시작" 한 종류만 저장됩니다.'));
        void load();
      }
    } catch (e) {
      const title = (id: string) => data?.tasks.find((t) => t.id === id)?.title ?? id;
      linkError =
        e instanceof ApiError && e.code === 'cycle'
          ? tr('‘{from}’ → ‘{to}’ 의존선은 순환이 생겨 만들 수 없습니다. 선을 지웠습니다.', { from: title(link.dst), to: title(link.src) })
          : tr('의존선을 저장하지 못했습니다: {error}', { error: errorText(e) });
      muted += 1;
      try {
        await ganttApi?.exec('delete-link', { id: ev.id });
      } finally {
        muted -= 1;
      }
    }
  }

  async function removeLink(id: string | number): Promise<void> {
    const link = linkById.get(id);
    if (!link) return;
    linkById.delete(id);
    try {
      await api.deleteLink(link);
      if (data) data.links = data.links.filter((l) => !(l.src === link.src && l.dst === link.dst));
    } catch (e) {
      toastError(e, tr('의존선을 지우지 못했습니다.'));
      void load();
    }
  }

  function init(ganttApiInstance: IApi): void {
    ganttApi = ganttApiInstance;
    const g = ganttApiInstance;
    g.on('update-task', (ev) => {
      if (muted > 0 || ev.inProgress) return;
      void saveDates(String(ev.id));
    });
    g.on('add-link', (ev) => {
      if (muted > 0) return;
      void addLink(ev);
    });
    // Lines of the document tree are not dependency lines: they cannot be removed here.
    g.intercept('delete-link', (ev) => !String(ev.id).startsWith('tree:'));
    g.on('delete-link', (ev) => {
      if (muted > 0) return;
      void removeLink(ev.id);
    });
    g.on('select-task', (ev) => {
      selectedId = String(ev.id);
    });
    // Double click (or Enter) asks for SVAR's editor; ours is the shared properties panel.
    g.intercept('show-editor', (ev) => {
      if (ev.id !== null && ev.id !== undefined) {
        focusTitle = false;
        panelId = String(ev.id);
      }
      return false;
    });
    // Structure changes go through the panel so they are saved; block the widget's own shortcuts.
    for (const action of ['delete-task', 'add-task', 'copy-task', 'move-task', 'indent-task'] as const) {
      g.intercept(action, () => false);
    }
    // Scroll only once the chart area exists and has been measured (the widget mounts it a little later).
    let tries = 0;
    const whenReady = () => {
      if (ganttApi !== g) return;
      const el = document.querySelector('.chart .wx-chart');
      if (g.getState()._chartWidth !== undefined && el) {
        // The widget's own scroll handler reads its element after the widget was destroyed when a
        // scroll event is still on its way (we remount on every re-feed). Drop such late events.
        el.addEventListener('scroll', (e) => !el.isConnected && e.stopImmediatePropagation(), { capture: true });
        placeChart(g);
      } else if (++tries < 120) requestAnimationFrame(whenReady);
    };
    requestAnimationFrame(whenReady);
  }

  async function createTask(): Promise<void> {
    if (creating) return;
    creating = true;
    try {
      const created = await api.createItem({ kind: 'task', title: tr('새 태스크'), status: 'todo', progress: 0, project: project || null });
      focusTitle = true;
      selectedId = created.id;
      panelId = created.id;
      await load();
    } catch (e) {
      toastError(e, tr('태스크를 만들지 못했습니다.'));
    } finally {
      creating = false;
    }
  }

  function onPanelChange(item: Item): void {
    void item;
    void load();
  }

  function entryHref(e: GanttTask['entries'][number]): string {
    return e.local_date ? `/journal/${e.local_date}?item=${encodeURIComponent(e.id)}` : '/journal';
  }
</script>

{#snippet chart()}
  {#key chartKey}
    <Gantt
      tasks={chartTasks}
      links={chartLinks}
      {scales}
      {columns}
      {highlightTime}
      taskTemplate={GanttName}
      {init}
      cellWidth={level.cell}
      cellHeight={32}
      scaleHeight={28}
      zoom={false}
    />
  {/key}
{/snippet}

<div class="view">
  <div class="view-head">
    <h1 class="view-title">{tr('간트')}</h1>
    <label class="inline">
      <span class="label">{tr('프로젝트')}</span>
      <select class="select" bind:value={project}>
        <option value="">{tr('전체')}</option>
        {#each lookups.projects as p (p.name)}<option value={p.name}>{p.name}</option>{/each}
      </select>
    </label>
    {#if loading && data}<span class="faint small">{tr('불러오는 중…')}</span>{/if}
    <div class="zoom" role="group" aria-label={tr('타임라인 확대/축소')}>
      <button class="btn ghost icon small" onclick={() => setZoom(zoom - 1)} disabled={zoom === 0} aria-label={tr('축소')} title={tr('축소 (더 긴 기간)')}>−</button>
      <span class="zoom-label" class:en={!isKorean}>{level.label}</span>
      <button class="btn ghost icon small" onclick={() => setZoom(zoom + 1)} disabled={zoom === ZOOMS.length - 1} aria-label={tr('확대')} title={tr('확대 (더 자세히)')}>+</button>
    </div>
    <span class="spacer"></span>
    {#if data}
      <span class="muted small"
        >{tr('일정 있는 항목 {n}', { n: scheduled.length })}{unscheduled.length > 0 ? ` · ${tr('날짜 없음 {n}', { n: unscheduled.length })}` : ''} · {tr('의존선 {n}', { n: data.links.length })}</span
      >
    {/if}
    <button class="btn primary" onclick={createTask} disabled={creating}><Icon name="plus" size={14} />{tr('새 태스크')}</button>
  </div>

  {#if linkError}
    <div class="banner" role="alert">
      <span>{linkError}</span>
      <button class="btn ghost icon small" onclick={() => (linkError = '')} aria-label={tr('알림 닫기')}><Icon name="close" size={12} /></button>
    </div>
  {/if}

  {#if error && !data}
    <StateBox kind="error" title={tr('간트를 불러오지 못했습니다')} {error} onretry={load} />
  {:else if !data}
    <StateBox kind="loading" title={tr('일정 불러오는 중…')} />
  {:else}
    <div class="layout" class:has-side={unscheduled.length > 0}>
      <div class="chart-col">
        {#if scheduled.length === 0}
          <StateBox kind="empty" title={tr('차트에 올릴 항목이 없습니다')}>
            <span>{tr('보드에 올린 문서·일지와 태스크 가운데 시작 날짜가 있는 것이 간트에 나타납니다. 보드에 항목을 올리거나, ‘날짜 없는 항목’ 목록에서 날짜를 넣으세요.')}</span>
            <button class="btn" onclick={createTask} disabled={creating}><Icon name="plus" size={14} />{tr('새 태스크')}</button>
          </StateBox>
        {:else}
          <div class="chart">
            {#if dark}
              <WillowDark fonts={false}>{@render chart()}</WillowDark>
            {:else}
              <Willow fonts={false}>{@render chart()}</Willow>
            {/if}
          </div>
        {/if}

        <div class="detail" aria-live="polite">
          {#if selected}
            <div class="row wrap">
              <strong><TitleText text={selected.title || tr('(제목 없음)')} /></strong>
              <span class="badge">{BOARD_KIND_LABEL[selected.kind] ?? selected.kind}</span>
              <span class="badge">{stateLabel(selected)}</span>
              {#if selected.kind === 'task'}<span class="muted small">{tr('진행 {n}%', { n: selected.progress ?? 0 })}</span>{/if}
              {#if selected.project}<span class="chip project">{selected.project}</span>{/if}
              {#each selected.tags as t (t)}<span class="chip tag">{t}</span>{/each}
              <span class="spacer"></span>
              <span class="small muted">{tr('실제')}</span>
              <span class="badge auto">{fmtMinutes(selected.actual_minutes)}</span>
              <button
                class="btn small"
                onclick={() => {
                  focusTitle = false;
                  panelId = selected.id;
                }}><Icon name="props" size={12} />{tr('속성')}</button
              >
            </div>
            {#if selected.entries.length > 0}
              <ul class="sessions">
                {#each selected.entries as e (e.id)}
                  <li>
                    <a class="mono" href={entryHref(e)}>{fmtDateTime(e.start_at, zone) || tr('일지')}</a>
                    <span class="grow"><TitleText text={e.title || tr('(제목 없음)')} /></span>
                    <span class="muted">{fmtMinutes(e.active_minutes)}</span>
                  </li>
                {/each}
              </ul>
            {:else if selected.kind === 'task'}
              <p class="faint small">{tr('연결된 세션이 없습니다. 일지 칸의 속성에서 ‘연결 태스크’ 로 이 태스크를 고르면 여기에 실제 시간이 쌓입니다.')}</p>
            {/if}
          {:else}
            <p class="faint small">
              {tr('막대를 끌면 날짜가, 끝을 당기면 기간이 저장됩니다. 선행 막대 오른쪽 끝의 동그라미를 누른 다음 뒤따를 막대 왼쪽 끝의 동그라미를 누르면 의존선이 생기고, 선을 누르면 지울 수 있습니다. 막대를 두 번 누르면 속성이 열립니다.')}
            </p>
          {/if}
        </div>
      </div>

      <!-- Only when there is something to list: an empty column would take the chart's width. -->
      {#if unscheduled.length > 0}
        <aside class="side" aria-label={tr('날짜 없는 항목')}>
          <div class="side-head">
            <strong>{tr('날짜 없는 항목')}</strong>
            <span class="faint">{unscheduled.length}</span>
          </div>
          <ul class="unsched">
            {#each unscheduled as t (t.id)}
              <li>
                <button
                  class:active={t.id === selectedId}
                  onclick={() => {
                    selectedId = t.id;
                    focusTitle = false;
                    panelId = t.id;
                  }}
                >
                  <span class="t"><TitleText text={t.title || tr('(제목 없음)')} /></span>
                  <span class="m">
                    <span class="badge">{BOARD_KIND_LABEL[t.kind] ?? t.kind}</span>
                    <span class="badge">{stateLabel(t)}</span>
                    {#if t.project}<span class="chip project">{t.project}</span>{/if}
                    {#if t.actual_minutes > 0}<span class="muted">{tr('실제 {time}', { time: fmtMinutes(t.actual_minutes) })}</span>{/if}
                  </span>
                </button>
              </li>
            {/each}
          </ul>
          <p class="faint small pad">{tr('누르면 속성이 열립니다. 시작·끝을 넣으면 차트로 옮겨집니다.')}</p>
        </aside>
      {/if}
    </div>
  {/if}
</div>

{#if panelId}
  {#key panelId}
    <PropertiesPanel
      itemId={panelId}
      {focusTitle}
      ganttTask={data?.tasks.find((t) => t.id === panelId) ?? null}
      onclose={() => (panelId = null)}
      onchange={onPanelChange}
      onlinks={() => void load()}
      ondeleted={() => {
        selectedId = null;
        void load();
      }}
    />
  {/key}
{/if}

<style>
  .zoom {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }
  .zoom .btn {
    font-size: 15px;
    line-height: 1;
  }
  .zoom-label {
    min-width: 58px;
    text-align: center;
    font-size: 12px;
    color: var(--text-2);
  }
  /* "Day (narrow)" is wider than '일 (좁게)'; one width keeps the + button still. */
  .zoom-label.en {
    min-width: 82px;
  }
  .inline {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .inline .select {
    width: auto;
    min-width: 110px;
  }
  .small {
    font-size: 12px;
  }
  .banner {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 12px 6px 20px;
    border-bottom: 1px solid var(--fail);
    background: var(--fail-soft);
    font-size: 13px;
  }
  .banner span {
    flex: 1;
  }
  .layout {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
  }
  .layout.has-side {
    grid-template-columns: minmax(0, 1fr) 248px;
  }
  .chart-col {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .chart {
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }
  .detail {
    display: grid;
    gap: 6px;
    min-height: 58px;
    max-height: 34%;
    padding: 8px 20px 10px;
    border-top: 1px solid var(--border);
    background: var(--surface);
    overflow: auto;
  }
  .sessions {
    display: grid;
    gap: 2px;
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: 12.5px;
  }
  .sessions li {
    display: flex;
    gap: 10px;
    padding: 2px 6px;
    border-radius: var(--radius-sm);
    background: var(--surface-2);
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .side {
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-left: 1px solid var(--border);
    background: var(--surface);
    overflow: auto;
  }
  .side-head {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 10px 12px 6px;
    font-size: 13px;
  }
  .pad {
    padding: 6px 12px;
  }
  .unsched {
    display: grid;
    gap: 2px;
    margin: 0;
    padding: 0 6px;
    list-style: none;
  }
  .unsched button {
    display: grid;
    gap: 3px;
    width: 100%;
    padding: 6px 8px;
    border: 1px solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    text-align: left;
    cursor: pointer;
  }
  .unsched button:hover {
    background: var(--surface-2);
  }
  .unsched button.active {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .unsched .t {
    font-size: 13.5px;
    font-weight: 600;
  }
  .unsched .m {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    font-size: 12px;
  }
  .chart-col :global(.state) {
    margin: 24px 20px;
  }

  /* ---- make SVAR Gantt follow the app theme: its skin is a set of --wx-* variables ---- */
  .chart :global(.wx-theme) {
    --wx-font-family: var(--font-sans);
    --wx-font-size: 13px;
    --wx-font-size-sm: 12px;
    --wx-color-primary: var(--accent);
    --wx-color-primary-font: var(--accent-text);
    --wx-color-font: var(--text);
    --wx-color-font-alt: var(--text-2);
    --wx-color-font-disabled: var(--text-3);
    --wx-background: var(--surface);
    --wx-background-alt: var(--surface-2);
    --wx-background-hover: var(--surface-3);
    --wx-border: 1px solid var(--border);
    --wx-icon-color: var(--text-3);
    --state-ops: color-mix(in srgb, #7a68c8 82%, var(--text));
    --wx-gantt-border: 1px solid var(--border);
    --wx-gantt-border-color: var(--border);
    --wx-gantt-select-color: var(--accent-soft);
    --wx-gantt-task-color: color-mix(in srgb, var(--accent) 22%, var(--surface));
    --wx-gantt-task-fill-color: color-mix(in srgb, var(--accent) 48%, var(--surface));
    --wx-gantt-task-border-color: var(--accent);
    --wx-gantt-task-border: 1px solid color-mix(in srgb, var(--accent) 70%, var(--surface));
    --wx-gantt-task-font-color: var(--text);
    --wx-gantt-link-color: var(--text-3);
    --wx-gantt-link-color-hovered: var(--text);
    --wx-gantt-bar-shadow: none;
    --wx-gantt-bar-border-radius: 4px;
    --wx-grid-header-font-color: var(--text-2);
    --wx-grid-header-text-transform: none;
    --wx-grid-body-font-color: var(--text);
    --wx-timescale-font-color: var(--text-2);
    --wx-timescale-text-transform: none;
    font-family: var(--font-sans);
  }
  .chart :global(.wx-weekend) {
    background: color-mix(in srgb, var(--surface-2) 70%, transparent);
  }
  /* Today: the date cell of the scale is filled, the column below it is tinted with a line on each side. */
  .chart :global(.ws-today) {
    background: color-mix(in srgb, var(--accent) 16%, transparent);
    box-shadow:
      inset 2px 0 0 var(--accent),
      inset -2px 0 0 var(--accent);
  }
  /* One hue per state, for the dot in the state column and for the bar. */
  .chart :global(:is(.st-planning, .wx-bar:has(.st-planning))) {
    --gs: var(--warn);
  }
  .chart :global(:is(.st-todo, .wx-bar:has(.st-todo))) {
    --gs: var(--unknown);
  }
  .chart :global(:is(.st-doing, .wx-bar:has(.st-doing))) {
    --gs: var(--accent);
  }
  .chart :global(:is(.st-ops, .wx-bar:has(.st-ops))) {
    --gs: var(--state-ops);
  }
  .chart :global(:is(.st-done, .wx-bar:has(.st-done))) {
    --gs: var(--ok);
  }
  .chart :global(:is(.st-cancelled, .wx-bar:has(.st-cancelled))) {
    --gs: var(--text-3);
  }
  .chart :global(.wx-bar:has([class*='st-'])) {
    --wx-gantt-task-color: color-mix(in srgb, var(--gs) 24%, var(--surface));
    --wx-gantt-task-fill-color: color-mix(in srgb, var(--gs) 50%, var(--surface));
    --wx-gantt-task-border-color: var(--gs);
    --wx-gantt-task-border: 1px solid color-mix(in srgb, var(--gs) 75%, var(--surface));
  }
  .chart :global(.wx-bar:has(.st-cancelled)) {
    opacity: 0.6;
    text-decoration: line-through;
  }
  .chart :global(.wx-gantt-holidays .ws-today) {
    position: absolute;
    height: 100%;
  }
  .chart :global(.wx-scale .ws-today) {
    background: var(--accent);
    color: var(--accent-text);
    font-weight: 700;
    box-shadow: none;
  }

  /* The icon font is not loaded (no external CDN), so draw the few icons the grid needs. */
  .chart :global([class*="wxi-"])::before {
    content: "";
    display: inline-block;
    width: 0;
    height: 0;
    vertical-align: middle;
  }
  .chart :global(.wxi-menu-right)::before {
    border-left: 5px solid currentColor;
    border-top: 4px solid transparent;
    border-bottom: 4px solid transparent;
  }
  .chart :global(.wxi-menu-down)::before {
    border-top: 5px solid currentColor;
    border-left: 4px solid transparent;
    border-right: 4px solid transparent;
  }
  .chart :global(.wxi-close)::before,
  .chart :global(.wxi-delete)::before {
    width: 10px;
    height: 10px;
    background:
      linear-gradient(45deg, transparent 44%, currentColor 44% 56%, transparent 56%),
      linear-gradient(-45deg, transparent 44%, currentColor 44% 56%, transparent 56%);
  }

  /* Below 1280px a side column would leave the chart too little width (at 1024px the widget would
     drop the timeline), so the undated tasks go under the chart as a wrapping row. */
  @media (max-width: 1279px) {
    .layout.has-side {
      grid-template-columns: minmax(0, 1fr);
      grid-template-rows: minmax(0, 1fr) auto;
    }
    .side {
      max-height: 132px;
      border-left: 0;
      border-top: 1px solid var(--border);
    }
    .unsched {
      display: flex;
      flex-wrap: wrap;
      gap: 4px;
    }
    .unsched button {
      width: auto;
      max-width: 280px;
      border-color: var(--border);
    }
  }
</style>
