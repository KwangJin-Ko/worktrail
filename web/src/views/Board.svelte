<script lang="ts">
  import TitleText from '../components/TitleText.svelte';
  import { APP_NAME } from '../lib/brand';
  // 보드: every item that has a progress state, one column per state. The state is a field of its own
  // (work_state), not a tag; a task's status is the same value. Cards move by drag, by the card menu
  // or by Shift+arrow keys; each move is one PATCH (plus sort_key writes when cards need numbering).
  import { onMount, tick } from 'svelte';
  import { api } from '../lib/api';
  import { arrowInput } from '../lib/arrows';
  import type { BoardData, Item, ItemInput, ItemLite, Kind, WorkState } from '../lib/types';
  import { BOARD_KIND_LABEL, KIND_LABEL, WORK_STATES, WORK_STATE_LABEL, itemHref, codeOf } from '../lib/labels';
  import { dropIndex, matchesText, neighbourState, planDrop } from '../lib/board';
  import { fmtTimeRange, toWall } from '../lib/time';
  import { isKorean, tr } from '../lib/i18n';
  import { navigate, router } from '../lib/router.svelte';
  import { toast, toastError, tz } from '../lib/stores.svelte';
  import Icon from '../components/Icon.svelte';
  import ProjectChip from '../components/ProjectChip.svelte';
  import PropertiesPanel from '../components/PropertiesPanel.svelte';
  import StateBox from '../components/StateBox.svelte';

  const DONE_DAYS = 30;
  const KINDS: { value: Kind | ''; label: string }[] = [
    { value: '', label: tr('전체') },
    { value: 'entry', label: BOARD_KIND_LABEL.entry },
    { value: 'task', label: BOARD_KIND_LABEL.task },
    { value: 'page', label: BOARD_KIND_LABEL.page },
  ];
  // Whole sentences per state: the Korean particle (으로/로) depends on the state's name.
  const MOVE_TO: Record<WorkState, string> = {
    planning: tr('기획으로 옮기기'),
    todo: tr('대기로 옮기기'),
    doing: tr('진행 중으로 옮기기'),
    ops: tr('운영으로 옮기기'),
    done: tr('완료로 옮기기'),
    cancelled: tr('취소로 옮기기'),
  };
  const MOVED_TO: Record<WorkState, (title: string) => string> = {
    planning: (title) => tr('‘{title}’ 을 기획으로 옮겼습니다.', { title }),
    todo: (title) => tr('‘{title}’ 을 대기로 옮겼습니다.', { title }),
    doing: (title) => tr('‘{title}’ 을 진행 중으로 옮겼습니다.', { title }),
    ops: (title) => tr('‘{title}’ 을 운영으로 옮겼습니다.', { title }),
    done: (title) => tr('‘{title}’ 을 완료로 옮겼습니다.', { title }),
    cancelled: (title) => tr('‘{title}’ 을 취소로 옮겼습니다.', { title }),
  };
  const COLLAPSED_KEY = 'worktrail.board.collapsed';
  const ALL_DONE_KEY = 'worktrail.board.allDone';

  function readStored<T>(key: string, fallback: T, ok: (v: unknown) => v is T): T {
    try {
      const raw = localStorage.getItem(key);
      if (raw === null) return fallback;
      const v: unknown = JSON.parse(raw);
      return ok(v) ? v : fallback;
    } catch {
      return fallback;
    }
  }
  function store(key: string, value: unknown): void {
    try {
      localStorage.setItem(key, JSON.stringify(value));
    } catch {
      /* storage unavailable */
    }
  }

  let data = $state<BoardData | null>(null);
  let error = $state<unknown>(null);
  let loading = $state(true);
  let reloadTick = $state(0);

  // The project filter lives in the URL (/board?project=), so project pages can link to it.
  const project = $derived(router.route.name === 'board' ? (router.route.query.get('project') ?? '') : '');
  function setProject(name: string): void {
    navigate(name ? `/board?project=${encodeURIComponent(name)}` : '/board', { replace: true });
  }
  let kind = $state<Kind | ''>('');
  let text = $state('');
  let allDone = $state(readStored(ALL_DONE_KEY, false, (v): v is boolean => typeof v === 'boolean'));
  // 취소 starts folded away: it is the column least looked at.
  let collapsed = $state<string[]>(readStored(COLLAPSED_KEY, ['cancelled'], (v): v is string[] => Array.isArray(v)));

  let propsId = $state<string | null>(null);
  let adding = $state<WorkState | null>(null);
  let addTitle = $state('');
  let addBusy = $state(false);
  let announce = $state('');
  let boardEl = $state<HTMLElement>();

  const zone = $derived(tz());
  const filtered = $derived(project !== '' || kind !== '' || text.trim() !== '');
  const total = $derived(data ? WORK_STATES.reduce((s, st) => s + data!.counts[st], 0) : 0);
  const shown = $derived.by(() => {
    const out = {} as Record<WorkState, ItemLite[]>;
    for (const st of WORK_STATES) out[st] = (data?.columns[st] ?? []).filter((c) => matchesText(c, text));
    return out;
  });
  const shownTotal = $derived(WORK_STATES.reduce((s, st) => s + shown[st].length, 0));
  const projectOptions = $derived.by(() => {
    const list = [...(data?.projects ?? [])];
    if (project && !list.includes(project)) list.push(project);
    return list;
  });

  $effect(() => {
    document.title = `${tr('보드')} · ${APP_NAME}`;
  });

  $effect(() => {
    const query = { project, kind, done_days: allDone ? 0 : DONE_DAYS };
    void reloadTick;
    const ctl = new AbortController();
    loading = true;
    api.board(query, ctl.signal).then(
      (res) => {
        data = res;
        error = null;
        loading = false;
      },
      (e) => {
        if (ctl.signal.aborted) return;
        error = e;
        loading = false;
      },
    );
    return () => ctl.abort();
  });

  onMount(() => {
    // States are also set from the journal, documents and the Gantt (maybe in another tab).
    const onVisible = () => {
      if (document.visibilityState === 'visible' && !drag && busy === 0) reloadTick += 1;
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      document.removeEventListener('visibilitychange', onVisible);
      endDrag();
    };
  });

  function setAllDone(on: boolean): void {
    allDone = on;
    store(ALL_DONE_KEY, on);
  }
  function setCollapsed(st: WorkState, on: boolean): void {
    collapsed = on ? [...collapsed.filter((s) => s !== st), st] : collapsed.filter((s) => s !== st);
    store(COLLAPSED_KEY, collapsed);
    if (on && adding === st) adding = null;
  }
  function clearFilters(): void {
    setProject('');
    kind = '';
    text = '';
  }

  const toLite = (item: Item | ItemLite): ItemLite => {
    const { body_md: _b, facts: _f, ...rest } = item as Item;
    return rest;
  };
  const titleOf = (c: ItemLite) =>
    c.title ||
    (c.kind === 'day' && c.local_date
      ? tr('{date} 하루 메모', { date: c.local_date })
      : tr('(제목 없는 {kind})', { kind: isKorean ? KIND_LABEL[c.kind] : KIND_LABEL[c.kind].toLowerCase() }));

  /** Date or time span of a card, in the owner's zone. */
  function whenText(c: ItemLite): string {
    const md = (iso: string) => {
      const w = toWall(iso, zone);
      return `${w.m}/${w.d}`;
    };
    if (c.kind === 'task') {
      if (!c.start_at) return '';
      const a = md(c.start_at);
      const b = c.end_at ? md(c.end_at) : '';
      return b && b !== a ? `${a} – ${b}` : a;
    }
    if (c.kind === 'page') return '';
    const day = c.local_date ? `${Number(c.local_date.slice(5, 7))}/${Number(c.local_date.slice(8, 10))}` : c.start_at ? md(c.start_at) : '';
    const span = c.kind === 'day' ? '' : fmtTimeRange(c.start_at, c.end_at, zone);
    return [day, span].filter(Boolean).join(' ');
  }

  function open(c: ItemLite): void {
    // A task has no page of its own to read: its form opens here. Everything else opens where it lives.
    if (c.kind === 'task') propsId = c.id;
    else navigate(itemHref(c));
  }

  // ---- moving ----
  let busy = $state(0);

  /** Index in the whole column for a position among the cards the text filter leaves visible. */
  function fullIndex(st: WorkState, visibleIndex: number, movedId: string): number {
    const vis = shown[st].filter((c) => c.id !== movedId);
    const full = (data?.columns[st] ?? []).filter((c) => c.id !== movedId);
    if (vis.length === 0) return 0;
    if (visibleIndex >= vis.length) return full.findIndex((c) => c.id === vis[vis.length - 1].id) + 1;
    return full.findIndex((c) => c.id === vis[Math.max(0, visibleIndex)].id);
  }

  /**
   * Put `card` at `index` of column `to` (index counts the column without the card).
   * The board changes at once; when the server refuses, it goes back and says so.
   */
  async function move(card: ItemLite, to: WorkState, index: number): Promise<boolean> {
    if (!data || !card.work_state) return false;
    const from = card.work_state;
    const target = data.columns[to].filter((c) => c.id !== card.id);
    const idx = Math.max(0, Math.min(index, target.length));
    const arriving = from !== to;
    if (!arriving && data.columns[to].findIndex((c) => c.id === card.id) === idx) return false;

    const changes = planDrop(target, card, idx, arriving);
    const keyOf = new Map(changes.map((c) => [c.id, c.sort_key]));
    const before = $state.snapshot(data) as BoardData;

    const moved: ItemLite = {
      ...($state.snapshot(card) as ItemLite),
      work_state: to,
      work_state_at: arriving ? new Date().toISOString() : card.work_state_at,
      status: card.kind === 'task' ? to : card.status,
      sort_key: keyOf.get(card.id) ?? card.sort_key,
    };
    const next = target.map((c) => (keyOf.has(c.id) ? { ...c, sort_key: keyOf.get(c.id)! } : c));
    next.splice(idx, 0, moved);
    if (arriving) {
      data.columns[from] = data.columns[from].filter((c) => c.id !== card.id);
      data.counts[from] -= 1;
      data.counts[to] += 1;
    }
    data.columns[to] = next;

    busy += 1;
    try {
      const patch: ItemInput = {};
      if (arriving) patch.work_state = to;
      if (keyOf.has(card.id)) patch.sort_key = keyOf.get(card.id);
      // Single-property writes: no If-Match, the last move wins (docs/api-v1.md).
      const saved = Object.keys(patch).length > 0 ? await api.patchItem(card.id, patch) : null;
      await Promise.all(changes.filter((c) => c.id !== card.id).map((c) => api.patchItem(c.id, { sort_key: c.sort_key })));
      if (saved && data) {
        const col = data.columns[to];
        const i = col.findIndex((c) => c.id === saved.id);
        if (i >= 0) col[i] = toLite(saved);
      }
      return true;
    } catch (e) {
      data = before;
      toastError(e, tr('‘{title}’ 카드를 옮기지 못해 원래 자리로 되돌렸습니다.', { title: titleOf(card) }));
      // Some of the numbering may have been written; show what the server really has.
      reloadTick += 1;
      return false;
    } finally {
      busy -= 1;
    }
  }

  /** Take a card off the board (not a task: a task always has a state). */
  async function takeOff(card: ItemLite): Promise<void> {
    if (!data || !card.work_state || card.kind === 'task') return;
    const from = card.work_state;
    const before = $state.snapshot(data) as BoardData;
    data.columns[from] = data.columns[from].filter((c) => c.id !== card.id);
    data.counts[from] -= 1;
    busy += 1;
    try {
      await api.patchItem(card.id, { work_state: null });
      announce = tr('‘{title}’ 을 보드에서 내렸습니다.', { title: titleOf(card) });
      toast(tr('‘{title}’ 을 보드에서 내렸습니다. 항목은 그대로 있습니다.', { title: titleOf(card) }), 'info', 5000, {
        label: tr('되돌리기'),
        run: () => {
          api.patchItem(card.id, { work_state: from }).then(
            () => (reloadTick += 1),
            (e) => toastError(e, tr('되돌리지 못했습니다.')),
          );
        },
      });
    } catch (e) {
      data = before;
      toastError(e, tr('보드에서 내리지 못했습니다.'));
    } finally {
      busy -= 1;
    }
  }

  async function focusCard(id: string): Promise<void> {
    await tick();
    document.getElementById(`bc-${id}`)?.focus();
  }

  /** Keyboard and menu: to the top of another column. */
  function moveToColumn(card: ItemLite, to: WorkState): void {
    if (collapsed.includes(to)) setCollapsed(to, false);
    announce = MOVED_TO[to](titleOf(card));
    void move(card, to, 0);
    void focusCard(card.id);
  }
  /** Keyboard and menu: one place up or down among the visible cards of its column. */
  function moveBy(card: ItemLite, step: -1 | 1): void {
    const st = card.work_state;
    if (!st) return;
    const vis = shown[st];
    const i = vis.findIndex((c) => c.id === card.id);
    const j = i + step;
    if (i < 0 || j < 0 || j >= vis.length) return;
    announce = tr('‘{title}’ 을 {state} 열의 {n}번째로 옮겼습니다.', { title: titleOf(card), state: WORK_STATE_LABEL[st], n: j + 1 });
    void move(card, st, fullIndex(st, j, card.id));
    void focusCard(card.id);
  }

  function onCardKeydown(e: KeyboardEvent, c: ItemLite): void {
    if (e.target !== e.currentTarget || e.ctrlKey || e.metaKey || e.altKey) return;
    const st = c.work_state;
    if (!st) return;
    const arrow = e.key === 'ArrowLeft' || e.key === 'ArrowRight' || e.key === 'ArrowUp' || e.key === 'ArrowDown';
    if (e.key === 'Enter') {
      e.preventDefault();
      open(c);
    } else if (arrow && e.shiftKey) {
      e.preventDefault();
      if (e.key === 'ArrowUp') moveBy(c, -1);
      else if (e.key === 'ArrowDown') moveBy(c, 1);
      else {
        const to = neighbourState(WORK_STATES, st, e.key === 'ArrowLeft' ? -1 : 1);
        if (to) moveToColumn(c, to);
      }
    } else if (arrow) {
      // Plain arrows walk the cards.
      e.preventDefault();
      const i = shown[st].findIndex((x) => x.id === c.id);
      let next: ItemLite | undefined;
      if (e.key === 'ArrowUp') next = shown[st][i - 1];
      else if (e.key === 'ArrowDown') next = shown[st][i + 1];
      else {
        const step = e.key === 'ArrowLeft' ? -1 : 1;
        for (let to = neighbourState(WORK_STATES, st, step); to && !next; to = neighbourState(WORK_STATES, to, step)) {
          if (!collapsed.includes(to) && shown[to].length > 0) next = shown[to][Math.min(i, shown[to].length - 1)];
        }
      }
      if (next) document.getElementById(`bc-${next.id}`)?.focus();
    }
  }

  // ---- card menu (one at a time, fixed so the column's scroll box does not cut it) ----
  let menu = $state<{ card: ItemLite; x: number; y: number } | null>(null);
  let menuEl = $state<HTMLElement>();

  function toggleMenu(e: MouseEvent, c: ItemLite): void {
    if (menu?.card.id === c.id) {
      menu = null;
      return;
    }
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const height = 250;
    menu = {
      card: c,
      x: Math.max(8, Math.min(r.right - 176, window.innerWidth - 184)),
      y: r.bottom + height > window.innerHeight ? Math.max(8, r.top - height) : r.bottom + 2,
    };
    void tick().then(() => menuEl?.querySelector<HTMLElement>('[role="menuitem"]:not(:disabled)')?.focus());
  }
  function closeMenu(refocus = true): void {
    if (!menu) return;
    const id = menu.card.id;
    menu = null;
    if (refocus) document.querySelector<HTMLElement>(`#bc-${CSS.escape(id)} .menu-btn`)?.focus();
  }
  function onMenuKeydown(e: KeyboardEvent): void {
    const items = [...(menuEl?.querySelectorAll<HTMLElement>('[role="menuitem"]:not(:disabled)') ?? [])];
    const i = items.indexOf(document.activeElement as HTMLElement);
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      closeMenu();
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      items[(i + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length]?.focus();
    } else if (e.key === 'Home' || e.key === 'End') {
      e.preventDefault();
      items[e.key === 'Home' ? 0 : items.length - 1]?.focus();
    } else if (e.key === 'Tab') {
      closeMenu(false);
    }
  }
  function run(action: (c: ItemLite) => void): void {
    if (!menu) return;
    const c = menu.card;
    menu = null;
    action(c);
  }

  // ---- drag with the pointer ----
  interface Drag {
    card: ItemLite;
    startX: number;
    startY: number;
    x: number;
    y: number;
    offX: number;
    offY: number;
    width: number;
    active: boolean;
    over: WorkState | null;
    index: number;
  }
  let drag = $state<Drag | null>(null);
  let suppressClick = false;

  function onCardPointerDown(e: PointerEvent, c: ItemLite): void {
    // Touch scrolls the column; on a touch screen cards move with the menu.
    if (e.button !== 0 || e.pointerType === 'touch' || drag) return;
    if ((e.target as Element).closest('.menu-btn')) return;
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    drag = {
      card: c, startX: e.clientX, startY: e.clientY, x: e.clientX, y: e.clientY,
      offX: e.clientX - r.left, offY: e.clientY - r.top, width: r.width, active: false, over: null, index: 0,
    };
    window.addEventListener('pointermove', onDragMove);
    window.addEventListener('pointerup', onDragUp);
    window.addEventListener('pointercancel', endDrag);
    window.addEventListener('keydown', onDragKey, true);
  }
  function endDrag(): void {
    window.removeEventListener('pointermove', onDragMove);
    window.removeEventListener('pointerup', onDragUp);
    window.removeEventListener('pointercancel', endDrag);
    window.removeEventListener('keydown', onDragKey, true);
    drag = null;
  }
  function onDragKey(e: KeyboardEvent): void {
    if (e.key !== 'Escape') return;
    e.preventDefault();
    e.stopPropagation();
    endDrag();
  }
  function onDragMove(e: PointerEvent): void {
    if (!drag || !boardEl) return;
    if (!drag.active && Math.hypot(e.clientX - drag.startX, e.clientY - drag.startY) < 6) return;
    if (!drag.active) {
      drag.active = true;
      menu = null;
      getSelection()?.removeAllRanges();
    }
    drag.x = e.clientX;
    drag.y = e.clientY;

    const br = boardEl.getBoundingClientRect();
    if (e.clientX < br.left + 36) boardEl.scrollLeft -= 18;
    else if (e.clientX > br.right - 36) boardEl.scrollLeft += 18;

    let over: WorkState | null = null;
    let index = 0;
    for (const col of boardEl.querySelectorAll<HTMLElement>('[data-col]')) {
      const r = col.getBoundingClientRect();
      if (e.clientX < r.left || e.clientX > r.right || e.clientY < br.top || e.clientY > br.bottom) continue;
      over = col.dataset.col as WorkState;
      const body = col.querySelector<HTMLElement>('.col-body');
      if (body) {
        const b = body.getBoundingClientRect();
        if (e.clientY < b.top + 28) body.scrollTop -= 14;
        else if (e.clientY > b.bottom - 28) body.scrollTop += 14;
      }
      const centres: number[] = [];
      for (const el of col.querySelectorAll<HTMLElement>('[data-card]')) {
        if (el.dataset.card === drag.card.id) continue;
        const cr = el.getBoundingClientRect();
        centres.push(cr.top + cr.height / 2);
      }
      index = dropIndex(centres, e.clientY);
      break;
    }
    drag.over = over;
    drag.index = index;
  }
  function onDragUp(): void {
    const d = drag;
    endDrag();
    if (!d?.active) return;
    // The click that follows this pointerup belongs to the drag, not to the card.
    suppressClick = true;
    setTimeout(() => (suppressClick = false), 0);
    if (d.over) void move(d.card, d.over, fullIndex(d.over, d.index, d.card.id));
  }
  function onCardClickCapture(e: MouseEvent): void {
    if (!suppressClick) return;
    e.preventDefault();
    e.stopPropagation();
  }
  function onCardClick(e: MouseEvent, c: ItemLite): void {
    if ((e.target as Element).closest('a, button')) return;
    open(c);
  }
  /** Slot (index among the other cards) in front of the i-th visible card of a column. */
  function slotBefore(st: WorkState, i: number): number {
    if (!drag) return -1;
    const own = shown[st].findIndex((c) => c.id === drag!.card.id);
    return own >= 0 && own < i ? i - 1 : i;
  }
  const marker = $derived(drag?.active && drag.over ? { state: drag.over, index: drag.index } : null);

  // ---- quick add ----
  function startAdd(st: WorkState): void {
    if (collapsed.includes(st)) setCollapsed(st, false);
    adding = st;
    addTitle = '';
  }
  async function submitAdd(st: WorkState): Promise<void> {
    const title = addTitle.normalize('NFC').trim();
    if (!title || addBusy || !data) return;
    addBusy = true;
    try {
      // Top of the column: a key only when the cards already there are keyed.
      const first = data.columns[st][0];
      const input: ItemInput & { kind: Kind } = { kind: 'task', title, status: st, project: project || null };
      if (first && first.sort_key !== null) input.sort_key = first.sort_key - 1;
      const created = await api.createItem(input);
      data.columns[st] = [toLite(created), ...data.columns[st]];
      data.counts[st] += 1;
      if (created.project && !data.projects.includes(created.project)) data.projects.push(created.project);
      addTitle = '';
      announce = tr('‘{title}’ 을 {state} 열에 추가했습니다.', { title, state: WORK_STATE_LABEL[st] });
    } catch (e) {
      toastError(e, tr('할 일을 추가하지 못했습니다.'));
    } finally {
      addBusy = false;
    }
  }
  function onAddKeydown(e: KeyboardEvent, st: WorkState): void {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Enter') {
      e.preventDefault();
      void submitAdd(st);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      adding = null;
    }
  }
  function focusNow(node: HTMLElement): void {
    node.focus();
  }
</script>

<svelte:window
  onpointerdown={(e) => {
    if (menu && !(e.target as Element).closest('.card-menu, .menu-btn')) closeMenu(false);
  }}
  onresize={() => (menu = null)}
/>

<div class="view">
  <div class="view-head">
    <h1 class="view-title">{tr('보드')}</h1>
    <label class="inline">
      <span class="label">{tr('프로젝트')}</span>
      <select class="select" value={project} onchange={(e) => setProject(e.currentTarget.value)}>
        <option value="">{tr('전체')}</option>
        {#each projectOptions as p (p)}<option value={p}>{p}</option>{/each}
      </select>
    </label>
    <div class="seg" role="group" aria-label={tr('종류')}>
      {#each KINDS as k (k.value)}
        <button aria-pressed={kind === k.value} onclick={() => (kind = k.value)}>{k.label}</button>
      {/each}
    </div>
    <label class="find">
      <Icon name="search" size={13} />
      <input bind:value={text} placeholder={tr('카드 찾기 (제목, 태그)')} aria-label={tr('카드 찾기')} autocomplete="off" spellcheck="false" />
      {#if text}
        <button class="btn ghost icon small" onclick={() => (text = '')} aria-label={tr('찾는 글자 지우기')}><Icon name="close" size={12} /></button>
      {/if}
    </label>
    <span class="spacer"></span>
    <span class="label" id="done-range">{tr('완료·취소')}</span>
    <div class="seg" role="group" aria-labelledby="done-range">
      <button aria-pressed={!allDone} onclick={() => setAllDone(false)} title={tr('최근 {n}일 안에 끝나거나 취소된 것만', { n: DONE_DAYS })}>{tr('최근 {n}일', { n: DONE_DAYS })}</button>
      <button aria-pressed={allDone} onclick={() => setAllDone(true)}>{tr('전체')}</button>
    </div>
  </div>

  <p class="sr-only" aria-live="polite">{announce}</p>

  {#if error && !data}
    <StateBox kind="error" title={tr('보드를 불러오지 못했습니다')} {error} onretry={() => (reloadTick += 1)} />
  {:else if !data}
    <StateBox kind="loading" title={tr('보드 불러오는 중…')} />
  {:else}
    {#if total === 0 && !filtered}
      <div class="state intro">
        <strong>{tr('아직 보드에 올린 것이 없습니다')}</strong>
        <span>{tr('진행 상태(대기 · 진행 중 · 완료 · 취소)를 붙인 일지 칸, 문서, 할 일이 여기에 열별로 모입니다. 진행 상태는 태그와 따로 저장됩니다.')}</span>
        <!-- Sentences with links inside them: written out per language instead of going through tr(). -->
        {#if isKorean}
          <ul>
            <li><a href="/journal">일지</a> 칸에 마우스를 올리거나 펼쳐서 <b>보드에 올리기</b>를 누릅니다. <a href="/search">검색</a> 결과에서도 됩니다.</li>
            <li><a href="/pages">문서</a> 제목 아래나 속성 창에서 <b>진행 상태</b>를 고릅니다.</li>
            <li>아래 열의 <b>+</b> 로 할 일을 바로 적습니다.</li>
          </ul>
        {:else}
          <ul>
            <li>Hover over or expand a <a href="/journal">journal</a> entry and press <b>Add to board</b>. This also works from <a href="/search">search</a> results.</li>
            <li>Choose a <b>progress state</b> below a <a href="/pages">document</a>'s title or in its properties.</li>
            <li>Use <b>+</b> on a column below to write a task right away.</li>
          </ul>
        {/if}
      </div>
    {:else if shownTotal === 0 && filtered}
      <div class="state intro">
        <strong>{tr('조건에 맞는 카드가 없습니다')}</strong>
        <button class="btn small" onclick={clearFilters}>{tr('필터 지우기')}</button>
      </div>
    {/if}
    {#if error}
      <p class="stale" role="alert">{tr('새로 불러오지 못해 조금 전 내용을 보여줍니다.')} <button class="btn small" onclick={() => (reloadTick += 1)}>{tr('다시 시도')}</button></p>
    {/if}

    <div class="board" class:dragging={drag?.active} class:dim={loading && filtered} bind:this={boardEl}>
      {#each WORK_STATES as st (st)}
        {@const cards = shown[st]}
        {@const hidden = data.counts[st] - data.columns[st].length}
        {#if collapsed.includes(st)}
          <section class="col collapsed" class:over={marker?.state === st} data-col={st} aria-label={tr('{state} {n}개 (접힘)', { state: WORK_STATE_LABEL[st], n: data.counts[st] })}>
            <button class="expand" onclick={() => setCollapsed(st, false)} title={tr('{state} 열 펼치기', { state: WORK_STATE_LABEL[st] })} aria-label={tr('{state} 열 펼치기 ({n}개)', { state: WORK_STATE_LABEL[st], n: data.counts[st] })} aria-expanded="false">
              <Icon name="right" size={11} />
              <span class={`wstate s-${st}`}>{WORK_STATE_LABEL[st]}</span>
              <span class="count">{data.counts[st]}</span>
            </button>
          </section>
        {:else}
          <section class="col" class:over={marker?.state === st} data-col={st} aria-labelledby={`col-${st}`}>
            <header class="col-head">
              <h2 id={`col-${st}`}><span class={`wstate s-${st}`}>{WORK_STATE_LABEL[st]}</span></h2>
              <span class="count" title={cards.length !== data.counts[st] ? tr('보이는 카드 {shown}개 · 전체 {total}개', { shown: cards.length, total: data.counts[st] }) : undefined}>
                {cards.length}{#if cards.length !== data.counts[st]}<span class="faint"> / {data.counts[st]}</span>{/if}
              </span>
              <span class="spacer"></span>
              <button class="btn ghost icon small" onclick={() => startAdd(st)} aria-label={tr('{state} 열에 할 일 추가', { state: WORK_STATE_LABEL[st] })} title={tr('할 일 추가')}>
                <Icon name="plus" size={13} />
              </button>
              <button class="btn ghost icon small" onclick={() => setCollapsed(st, true)} aria-label={tr('{state} 열 접기', { state: WORK_STATE_LABEL[st] })} title={tr('열 접기')} aria-expanded="true">
                <Icon name="left" size={11} />
              </button>
            </header>

            {#if adding === st}
              <div class="add">
                <input
                  class="input"
                  bind:value={addTitle}
                  onkeydown={(e) => onAddKeydown(e, st)}
                  placeholder={tr('할 일 제목 · Enter 로 추가')}
                  aria-label={tr('{state} 열에 추가할 할 일 제목', { state: WORK_STATE_LABEL[st] })}
                  disabled={addBusy}
                  use:focusNow
                  use:arrowInput
                />
                <div class="row">
                  <span class="faint hint">{project ? tr('프로젝트 {project} · Esc 닫기', { project }) : tr('Esc 닫기')}</span>
                  <span class="spacer"></span>
                  <button class="btn small" onclick={() => (adding = null)}>{tr('닫기')}</button>
                  <button class="btn small primary" onclick={() => submitAdd(st)} disabled={addBusy || !addTitle.trim()}>{tr('추가')}</button>
                </div>
              </div>
            {/if}

            <ul class="col-body">
              {#each cards as c, i (c.id)}
                {#if marker?.state === st && marker.index === slotBefore(st, i) && c.id !== drag?.card.id}
                  <li class="drop-line" aria-hidden="true"></li>
                {/if}
                <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
                <li
                  class={`bcard k-${c.kind} in-${st}`}
                  class:lifted={drag?.active && drag.card.id === c.id}
                  id={`bc-${c.id}`}
                  data-card={c.id}
                  tabindex="0"
                  aria-label={`${BOARD_KIND_LABEL[c.kind]}: ${titleOf(c)}`}
                  aria-keyshortcuts="Shift+ArrowLeft Shift+ArrowRight Shift+ArrowUp Shift+ArrowDown"
                  onkeydown={(e) => onCardKeydown(e, c)}
                  onpointerdown={(e) => onCardPointerDown(e, c)}
                  onclickcapture={onCardClickCapture}
                  onclick={(e) => onCardClick(e, c)}
                  ondragstart={(e) => e.preventDefault()}
                >
                  <div class="top">
                    <span class={`badge kind`}>{BOARD_KIND_LABEL[c.kind]}</span>
                    {#if codeOf(c)}<span class="code">{codeOf(c)}</span>{/if}
                    <span class="spacer"></span>
                    <button
                      class="btn ghost icon small menu-btn"
                      aria-haspopup="menu"
                      aria-expanded={menu?.card.id === c.id}
                      aria-label={tr('‘{title}’ 옮기기 메뉴', { title: titleOf(c) })}
                      title={tr('옮기기')}
                      onclick={(e) => toggleMenu(e, c)}
                    >
                      <Icon name="more" size={14} />
                    </button>
                  </div>
                  {#if c.kind === 'task'}
                    <button class="title" onclick={() => open(c)} title={tr('속성 열기')}><TitleText text={titleOf(c)} /></button>
                  {:else}
                    <a class="title" href={itemHref(c)} draggable="false"><TitleText text={titleOf(c)} /></a>
                  {/if}
                  {#if c.project || whenText(c)}
                    <div class="foot">
                      {#if c.project}<ProjectChip name={c.project} />{/if}
                      {#if whenText(c)}<span class="when mono">{whenText(c)}</span>{/if}
                    </div>
                  {/if}
                  {#if c.tags.length > 0}
                    <div class="tags">
                      {#each c.tags.slice(0, 4) as t (t)}<span class="chip tag">{t}</span>{/each}
                      {#if c.tags.length > 4}<span class="faint more-tags">+{c.tags.length - 4}</span>{/if}
                    </div>
                  {/if}
                </li>
              {/each}
              {#if marker?.state === st && marker.index >= cards.filter((c) => c.id !== drag?.card.id).length}
                <li class="drop-line" aria-hidden="true"></li>
              {/if}
              {#if cards.length === 0 && !(marker?.state === st)}
                <li class="none faint">{text.trim() && data.columns[st].length > 0 ? tr('찾는 글자에 맞는 카드 없음') : tr('카드 없음')}</li>
              {/if}
              {#if hidden > 0 && (st === 'done' || st === 'cancelled') && !allDone}
                <li class="older">
                  <button class="btn ghost small" onclick={() => setAllDone(true)}>{tr('{days}일보다 오래된 {n}개 더 보기', { days: DONE_DAYS, n: hidden })}</button>
                </li>
              {/if}
            </ul>
          </section>
        {/if}
      {/each}
    </div>
    <p class="keys faint">
      {#if isKorean}
        카드를 끌어 열과 순서를 바꿉니다 · 키보드: 카드에서 <kbd>Shift</kbd> <kbd>←</kbd> <kbd>→</kbd> 열 이동, <kbd>Shift</kbd> <kbd>↑</kbd> <kbd>↓</kbd> 순서, <kbd>Enter</kbd> 열기
      {:else}
        Drag a card to change its column and order · Keyboard, on a card: <kbd>Shift</kbd> <kbd>←</kbd> <kbd>→</kbd> change column, <kbd>Shift</kbd> <kbd>↑</kbd> <kbd>↓</kbd> reorder, <kbd>Enter</kbd> open
      {/if}
    </p>
  {/if}
</div>

{#if drag?.active}
  <div class="drag-ghost" style={`left:${drag.x - drag.offX}px;top:${drag.y - drag.offY}px;width:${drag.width}px`} aria-hidden="true">
    <span class="badge kind">{BOARD_KIND_LABEL[drag.card.kind]}</span>
    <span class="gt"><TitleText text={titleOf(drag.card)} /></span>
  </div>
{/if}

{#if menu}
  {@const c = menu.card}
  {@const vis = c.work_state ? shown[c.work_state] : []}
  {@const at = vis.findIndex((x) => x.id === c.id)}
  <!-- svelte-ignore a11y_interactive_supports_focus -->
  <div class="card-menu" role="menu" aria-label={tr('‘{title}’ 옮기기', { title: titleOf(c) })} style={`left:${menu.x}px;top:${menu.y}px`} bind:this={menuEl} onkeydown={onMenuKeydown}>
    {#each WORK_STATES.filter((s) => s !== c.work_state) as st (st)}
      <button role="menuitem" onclick={() => run((x) => moveToColumn(x, st))}>
        <span class={`wstate s-${st}`}>{MOVE_TO[st]}</span>
      </button>
    {/each}
    <hr />
    <button role="menuitem" disabled={at <= 0} onclick={() => run((x) => moveBy(x, -1))}><Icon name="up" size={12} />{tr('위로')}</button>
    <button role="menuitem" disabled={at < 0 || at >= vis.length - 1} onclick={() => run((x) => moveBy(x, 1))}><Icon name="down" size={12} />{tr('아래로')}</button>
    <hr />
    <button role="menuitem" onclick={() => run((x) => (propsId = x.id))}><Icon name="props" size={12} />{tr('속성')}</button>
    {#if c.kind !== 'task'}
      <button role="menuitem" onclick={() => run((x) => void takeOff(x))} title={tr('진행 상태만 지웁니다. 항목은 그대로 남습니다.')}>
        <Icon name="close" size={12} />{tr('보드에서 내리기')}
      </button>
    {/if}
  </div>
{/if}

{#if propsId}
  <PropertiesPanel
    itemId={propsId}
    onclose={() => (propsId = null)}
    onchange={() => (reloadTick += 1)}
    ondeleted={() => (reloadTick += 1)}
  />
{/if}

<style>
  .inline {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .inline .select {
    width: auto;
    max-width: 180px;
    min-height: 28px;
    padding: 2px 6px;
  }
  .find {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 220px;
    height: 30px;
    padding: 0 4px 0 8px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--bg);
    color: var(--text-3);
  }
  .find:focus-within {
    outline: 2px solid var(--focus);
    outline-offset: -1px;
  }
  .find input {
    flex: 1;
    min-width: 0;
    border: 0;
    background: transparent;
    color: var(--text);
    font-size: 13px;
    outline: none;
  }
  .intro {
    max-width: 640px;
    margin: 12px 16px 0;
  }
  .intro ul {
    margin: 0;
    padding-left: 18px;
  }
  .intro b {
    color: var(--text);
  }
  .stale {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 10px 16px 0;
    padding: 6px 10px;
    border-radius: var(--radius-sm);
    background: var(--warn-soft);
    font-size: 12.5px;
  }
  .board {
    flex: 1;
    min-height: 0;
    display: flex;
    align-items: stretch;
    gap: 10px;
    padding: 12px 16px 6px;
    overflow-x: auto;
  }
  .board.dim {
    opacity: 0.7;
  }
  .board.dragging {
    cursor: grabbing;
    user-select: none;
  }
  .col {
    flex: 1 1 0;
    min-width: 236px;
    max-width: 460px;
    min-height: 0;
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface-2);
  }
  .col.over {
    border-color: var(--accent);
    box-shadow: 0 0 0 2px var(--accent-soft);
  }
  .col.collapsed {
    flex: 0 0 40px;
    min-width: 40px;
  }
  .expand {
    flex: 1;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 10px 0;
    border: 0;
    border-radius: var(--radius);
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
  }
  .expand:hover {
    background: var(--surface-3);
  }
  .expand .wstate {
    writing-mode: vertical-rl;
    gap: 6px;
  }
  .col-head {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 7px 6px 5px 10px;
  }
  .col-head h2 {
    font-size: 13px;
  }
  .col-head .wstate {
    font-size: 13px;
    font-weight: 700;
  }
  .count {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-2);
    font-variant-numeric: tabular-nums;
  }
  .add {
    display: grid;
    gap: 5px;
    margin: 0 8px 6px;
    padding: 6px;
    border: 1px solid var(--accent);
    border-radius: var(--radius-sm);
    background: var(--surface);
  }
  .hint {
    font-size: 11.5px;
  }
  .col-body {
    flex: 1;
    min-height: 40px;
    display: grid;
    align-content: start;
    gap: 6px;
    margin: 0;
    padding: 2px 8px 10px;
    overflow-y: auto;
    list-style: none;
  }
  .bcard {
    display: grid;
    gap: 4px;
    padding: 7px 6px 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface);
    cursor: grab;
    user-select: none;
  }
  .bcard:hover {
    border-color: var(--border-strong);
  }
  .bcard.lifted {
    opacity: 0.35;
  }
  .top {
    display: flex;
    align-items: center;
    gap: 5px;
    min-height: 24px;
    min-width: 0;
  }
  .foot {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px 6px;
    min-width: 0;
  }
  .foot :global(.chip) {
    min-width: 0;
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    display: inline-block;
    line-height: 20px;
  }
  .kind {
    flex: none;
  }
  .k-entry .kind {
    border-color: transparent;
    background: var(--actual-soft);
    color: var(--actual-soft-text);
  }
  .k-page .kind {
    border-color: transparent;
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .when {
    flex: none;
    font-size: 11.5px;
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .menu-btn {
    flex: none;
    color: var(--text-3);
  }
  .title {
    justify-self: start;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text);
    font-size: 13.5px;
    font-weight: 600;
    line-height: 1.4;
    text-align: left;
    text-decoration: none;
    cursor: pointer;
  }
  .title:hover {
    text-decoration: underline;
    text-decoration-color: var(--border-strong);
    text-underline-offset: 3px;
  }
  .in-done .title {
    color: var(--text-2);
  }
  .in-cancelled .title {
    color: var(--text-3);
    text-decoration: line-through;
  }
  .tags {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 3px;
  }
  .tags .chip {
    height: 18px;
    padding: 0 6px;
    font-size: 11.5px;
  }
  .more-tags {
    font-size: 11.5px;
  }
  .drop-line {
    height: 3px;
    margin: -1px 0;
    border-radius: 2px;
    background: var(--accent);
  }
  .none {
    padding: 10px 4px;
    font-size: 12.5px;
    text-align: center;
  }
  .older {
    justify-self: center;
  }
  .keys {
    margin: 0;
    padding: 0 16px 8px;
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .drag-ghost {
    position: fixed;
    z-index: 60;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 8px 10px;
    border: 1px solid var(--accent);
    border-radius: var(--radius-sm);
    background: var(--surface);
    box-shadow: var(--shadow);
    pointer-events: none;
    transform: rotate(1.2deg);
  }
  .drag-ghost .gt {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 13.5px;
    font-weight: 600;
  }
  .card-menu {
    position: fixed;
    z-index: 50;
    display: grid;
    width: 176px;
    padding: 4px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow);
  }
  .card-menu button {
    display: flex;
    align-items: center;
    gap: 7px;
    height: 28px;
    padding: 0 8px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text);
    font-size: 13px;
    text-align: left;
    cursor: pointer;
  }
  .card-menu button:hover:not(:disabled),
  .card-menu button:focus-visible {
    background: var(--surface-2);
  }
  .card-menu button:disabled {
    color: var(--text-3);
    opacity: 0.6;
    cursor: default;
  }
  .card-menu .wstate {
    font-size: 13px;
    font-weight: 400;
    color: var(--text);
  }
  .card-menu hr {
    width: 100%;
    margin: 3px 0;
    border: 0;
    border-top: 1px solid var(--border);
  }
  @media (max-width: 1100px) {
    .find {
      width: 170px;
    }
    .view-head {
      padding-left: 14px;
      padding-right: 14px;
    }
  }
</style>
