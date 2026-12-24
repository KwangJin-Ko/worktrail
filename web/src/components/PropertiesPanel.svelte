<script lang="ts">
  import TitleText from './TitleText.svelte';
  // The shared properties panel: one component for every item kind (design section 9).
  // Each control saves on commit with If-Match; a conflict reloads the server's version.
  // Text and time controls commit when the owner leaves them (or presses Enter), so one edit is one PATCH.
  import { onMount, untrack, type Snippet } from 'svelte';
  import { ApiError, api, errorText } from '../lib/api';
  import type { GanttTask, Item, ItemDetail, ItemInput, ItemLite, Kind, Link } from '../lib/types';
  import { ENTRY_STATUS_LABEL, KIND_LABEL, SOURCE_LABEL, TASK_STATUS_LABEL, VIEW_OF, itemHref, originOf } from '../lib/labels';
  import { editedLocalInput, fmtDateTime, fmtMinutes, fmtTimeRange, fromLocalInput, toLocalInput } from '../lib/time';
  import { router } from '../lib/router.svelte';
  import { loadLookups, lookups, toast, toastError, tz } from '../lib/stores.svelte';
  import Icon from './Icon.svelte';
  import RevisionsDialog from './RevisionsDialog.svelte';
  import StateBox from './StateBox.svelte';
  import TagInput from './TagInput.svelte';
  import WorkStateControl from './WorkStateControl.svelte';
  import { tr } from '../lib/i18n';
  import { arrowInput } from '../lib/arrows';

  let {
    itemId,
    onclose,
    onchange,
    ondeleted,
    onlinks,
    ganttTask = null,
    focusTitle = false,
    docked = false,
    brief = false,
    place,
  }: {
    itemId: string;
    onclose: () => void;
    /** The item was saved (or reloaded after a conflict). */
    onchange?: (item: Item) => void;
    ondeleted?: (id: string) => void;
    /** Links of the item changed (dependencies, linked task). */
    onlinks?: () => void;
    /** Gantt row for a task: actual minutes and linked sessions. */
    ganttTask?: GanttTask | null;
    focusTitle?: boolean;
    /** Part of the page beside the content (always there) instead of a sheet over it. */
    docked?: boolean;
    /** Leaves out what the page already offers in its head (title, state, tags, history). */
    brief?: boolean;
    /** Fields only the page knows, shown first (a document's number and parent on a phone). */
    place?: Snippet;
  } = $props();

  let detail = $state<ItemDetail | null>(null);
  let error = $state<unknown>(null);
  let saving = $state(0);
  let savedAt = $state<string | null>(null);
  let fieldError = $state('');
  let linkError = $state('');
  let confirmDelete = $state(false);
  let showRevisions = $state(false);
  let tasks = $state<ItemLite[] | null>(null);
  let newDep = $state('');

  // Drafts for the text-like controls; they follow the item whenever a new version arrives.
  let dTitle = $state('');
  let dProject = $state('');
  let dStart = $state('');
  let dEnd = $state('');
  let dProgress = $state(0);
  let timeNote = $state('');
  // Time values already on their way to the server, so a second blur before the answer sends nothing.
  let sentTime: { start_at?: string; end_at?: string } = {};
  // Whole phrases, so each language orders the words its own way.
  const OPEN_IN: Record<Kind, string> = {
    entry: tr('일지에서 열기'),
    day: tr('일지에서 열기'),
    page: tr('문서에서 열기'),
    task: tr('간트에서 열기'),
    block: tr('타임테이블에서 열기'),
  };
  const TIME_ORDER = tr('끝 시각이 시작보다 빠릅니다.');

  // Keyboard: focus moves into the panel when it opens and goes back to where it was when it closes
  // (the 속성 button, a chart bar, ...), so the callers need no focus code of their own.
  let opener: HTMLElement | null =
    document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null;
  const here = () => location.pathname + location.search;
  let openedAt = here();
  let panelEl = $state<HTMLElement>();
  let elTitle = $state<HTMLInputElement>();
  let elProject = $state<HTMLInputElement>();
  let elStart = $state<HTMLInputElement>();
  let elEnd = $state<HTMLInputElement>();

  onMount(() => {
    const el = panelEl;
    // A new item puts the caret in its title instead (focusIf), once the form is there.
    if (!docked) el?.focus({ preventScroll: true });
    return () => {
      const now = document.activeElement;
      // Only when focus was still ours: closing by a click elsewhere must not pull it back.
      const ours = !now || now === document.body || !!el?.contains(now);
      if (opener?.isConnected && ours) opener.focus({ preventScroll: true });
    };
  });

  // A view may point the open panel at another item instead of mounting a new one (속성 on another
  // card of the same day). That is opening it again: the new button is where focus returns to.
  // After a navigation the focus is left where the owner put it.
  let mounted = false;
  $effect(() => {
    void itemId;
    untrack(() => {
      const url = here();
      const now = document.activeElement;
      if (!docked && mounted && url === openedAt && now instanceof HTMLElement && now !== document.body && !panelEl?.contains(now)) {
        opener = now;
        panelEl?.focus({ preventScroll: true });
      }
      mounted = true;
      openedAt = url;
    });
  });

  const zone = $derived(tz());
  const item = $derived(detail?.item ?? null);
  const kind = $derived(item?.kind ?? null);
  const hasTime = $derived(kind === 'entry' || kind === 'block' || kind === 'task');
  const needsTasks = $derived(kind === 'entry' || kind === 'block' || kind === 'task');
  const loggedTask = $derived(detail?.links_out.find((l) => l.rel === 'logs')?.dst ?? '');
  const deps = $derived(detail?.links_out.filter((l) => l.rel === 'depends_on').map((l) => l.dst) ?? []);
  const taskTitle = (id: string) => tasks?.find((t) => t.id === id)?.title ?? tr('(알 수 없는 태스크)');

  /**
   * Drafts follow the item. After a save the control the owner is typing in right now is left alone:
   * the answer to the previous field's PATCH must not wipe a half-typed value in the next one.
   */
  function syncDrafts(it: Item, all = false): void {
    const focused = all ? null : document.activeElement;
    // (a control that is not rendered is null as well, so test for the element first)
    const typing = (el: HTMLElement | null | undefined) => !!el && el === focused;
    if (!typing(elTitle)) dTitle = it.title;
    if (!typing(elProject)) dProject = it.project ?? '';
    if (!typing(elStart)) dStart = toLocalInput(it.start_at, zone);
    if (!typing(elEnd)) dEnd = toLocalInput(it.end_at, zone);
    dProgress = it.progress ?? 0;
    sentTime = {};
  }

  /**
   * The control that has the focus, when it holds something typed (no longer what it showed of the
   * item it was filled from), as the way it reads its value off an item; null when there is none.
   */
  function typedInFocus(shown: Item): ((it: Item) => string) | null {
    const el = document.activeElement;
    const typed = (control: HTMLInputElement | undefined, draft: string, value: (it: Item) => string) =>
      !!el && el === control && draft !== value(shown) ? value : null;
    return (
      typed(elTitle, dTitle, (it) => it.title) ??
      typed(elProject, dProject, (it) => it.project ?? '') ??
      typed(elStart, dStart, (it) => toLocalInput(it.start_at, zone)) ??
      typed(elEnd, dEnd, (it) => toLocalInput(it.end_at, zone))
    );
  }

  async function load(id: string): Promise<void> {
    // The item that is already shown may be handed over again: the view around the panel loaded
    // its list again, or the item was saved there. Then the form stays as it is, with what is
    // being typed in it, and only takes the newer version (the next save here goes on top of it).
    const again = detail?.item.id === id;
    error = null;
    if (!again) {
      detail = null;
      fieldError = '';
      linkError = '';
      confirmDelete = false;
      savedAt = null;
    }
    try {
      const d = await api.getItem(id);
      if (id !== itemId) return;
      // What is on screen by now (an earlier load may have been answered meanwhile).
      const shown = detail?.item.id === id ? detail.item : null;
      // Not behind a save of this panel that was answered while this was on its way.
      if (shown && Date.parse(d.item.updated_at) < Date.parse(shown.updated_at)) return;
      const typed = shown ? typedInFocus(shown) : null;
      // The field being typed in was changed elsewhere as well (Claude renamed the document, the
      // title was changed in the view around the panel): the form stays on the version the typing
      // started from, so that its save is refused and says so (see send) instead of writing over
      // that change.
      if (shown && typed && typed(d.item) !== typed(shown)) return;
      detail = d;
      // A control with typed text is left alone. One that only has the focus follows like the
      // others: left with the old value, it would put that back over a change made elsewhere
      // as soon as the owner leaves it.
      syncDrafts(d.item, !typed);
    } catch (e) {
      // A failed reload leaves what is shown; a save says so if it is behind.
      if (id === itemId && detail?.item.id !== id) error = e;
    }
  }

  $effect(() => {
    const id = itemId;
    // Only the id starts a load, not what load() looks at (the item that is shown).
    untrack(() => void load(id));
    void loadLookups();
  });

  $effect(() => {
    if (!needsTasks || tasks !== null) return;
    api.listItemsLite({ kind: 'task' }).then(
      (list) => (tasks = list),
      () => (tasks = []),
    );
  });

  // Saves run one after another: each PATCH carries the updated_at the previous one returned, so two
  // quick changes (title, then status) do not trip over each other's If-Match.
  let queue: Promise<void> = Promise.resolve();
  function patch(p: ItemInput): Promise<void> {
    saving += 1;
    queue = queue.then(() => send(p)).finally(() => (saving -= 1));
    return queue;
  }
  async function send(p: ItemInput): Promise<void> {
    if (!detail) return;
    fieldError = '';
    try {
      const updated = await api.patchItem(detail.item.id, p, detail.item.updated_at);
      detail.item = updated;
      syncDrafts(updated);
      savedAt = updated.updated_at;
      onchange?.(updated);
      if ('tags' in p || 'project' in p) void loadLookups(true);
    } catch (e) {
      if (e instanceof ApiError && e.code === 'conflict' && e.current) {
        detail.item = e.current;
        syncDrafts(e.current);
        onchange?.(e.current);
        fieldError = tr('다른 곳에서 먼저 수정되어 최신 내용으로 바꿨습니다. 다시 고쳐 주세요.');
      } else {
        fieldError = errorText(e);
        syncDrafts(detail.item);
      }
    }
  }

  function commitTitle(): void {
    if (!item || dTitle === item.title) return;
    void patch({ title: dTitle.normalize('NFC') });
  }
  function commitProject(): void {
    if (!item) return;
    const v = dProject.trim().normalize('NFC') || null;
    if (v === item.project) return;
    void patch({ project: v });
  }

  /**
   * Runs when the owner leaves a time control (blur or Enter), never while a segment is being typed.
   * A datetime-local control reports '' until every segment is filled, so an empty value means
   * "unfinished", not "clear": it is put back and nothing is sent. Clearing is the 지우기 button.
   */
  function commitTime(): void {
    if (!item) return;
    timeNote = '';
    if (fieldError === TIME_ORDER) fieldError = '';
    let unfinished = false;
    if (dStart === '' && item.start_at) {
      dStart = toLocalInput(item.start_at, zone);
      unfinished = true;
    }
    if (dEnd === '' && item.end_at) {
      dEnd = toLocalInput(item.end_at, zone);
      unfinished = true;
    }
    if (unfinished) {
      timeNote =
        item.kind === 'block'
          ? tr('시각을 끝까지 넣지 않아 저장하지 않고 되돌렸습니다.')
          : tr('시각을 끝까지 넣지 않아 저장하지 않고 되돌렸습니다. 시간을 없애려면 ‘지우기’ 를 누르세요.');
    }
    const start = fromLocalInput(dStart, zone);
    const end = fromLocalInput(dEnd, zone);
    if (start && end && Date.parse(end) < Date.parse(start)) {
      fieldError = TIME_ORDER;
      return;
    }
    // Only the control that was really edited is sent: the other keeps its seconds and, on an
    // automatic entry, stays unlocked.
    const p: ItemInput = {};
    const newStart = editedLocalInput(dStart, item.start_at, zone);
    const newEnd = editedLocalInput(dEnd, item.end_at, zone);
    if (newStart && newStart !== sentTime.start_at) p.start_at = newStart;
    if (newEnd && newEnd !== sentTime.end_at) p.end_at = newEnd;
    if (Object.keys(p).length === 0) return;
    sentTime = { ...sentTime, ...(p as { start_at?: string; end_at?: string }) };
    void patch(p);
  }

  /** The explicit way to remove a time: one PATCH with null. */
  function clearTime(which: 'start' | 'end'): void {
    if (!item) return;
    timeNote = '';
    const p: ItemInput = which === 'start' ? { start_at: null } : { end_at: null };
    // A task without a start has no place on the chart, so its end goes with it.
    if (which === 'start' && item.kind === 'task' && item.end_at) p.end_at = null;
    void patch(p);
  }

  /** Enter leaves the control; leaving it is what saves (so Enter does not save twice). */
  function blurOnEnter(e: KeyboardEvent): void {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Enter') {
      e.preventDefault();
      (e.currentTarget as HTMLElement).blur();
    }
  }

  async function setLoggedTask(taskId: string): Promise<void> {
    if (!detail) return;
    linkError = '';
    const id = detail.item.id;
    try {
      for (const l of detail.links_out.filter((x) => x.rel === 'logs')) await api.deleteLink(l);
      const rest = detail.links_out.filter((x) => x.rel !== 'logs');
      if (taskId) {
        const link: Link = { src: id, dst: taskId, rel: 'logs' };
        await api.putLink(link);
        rest.push(link);
      }
      detail.links_out = rest;
      onlinks?.();
    } catch (e) {
      linkError = errorText(e);
    }
  }

  async function addDep(): Promise<void> {
    if (!detail || !newDep) return;
    linkError = '';
    const link: Link = { src: detail.item.id, dst: newDep, rel: 'depends_on' };
    try {
      await api.putLink(link);
      if (!detail.links_out.some((l) => l.rel === link.rel && l.dst === link.dst)) detail.links_out.push(link);
      newDep = '';
      onlinks?.();
    } catch (e) {
      linkError =
        e instanceof ApiError && e.code === 'cycle'
          ? tr('‘{title}’ 를 선행으로 두면 순환 의존이 생겨 연결할 수 없습니다.', { title: taskTitle(link.dst) })
          : errorText(e);
    }
  }

  async function removeDep(dst: string): Promise<void> {
    if (!detail) return;
    linkError = '';
    try {
      await api.deleteLink({ src: detail.item.id, dst, rel: 'depends_on' });
      detail.links_out = detail.links_out.filter((l) => !(l.rel === 'depends_on' && l.dst === dst));
      onlinks?.();
    } catch (e) {
      linkError = errorText(e);
    }
  }

  async function remove(): Promise<void> {
    if (!item) return;
    const id = item.id;
    const label = item.title || KIND_LABEL[item.kind];
    try {
      await api.deleteItem(id);
      ondeleted?.(id);
      toast(tr('‘{label}’ 삭제했습니다.', { label }), 'info', 5000, {
        label: tr('되돌리기'),
        run: () => {
          api.restoreItem(id).then(
            (restored) => onchange?.(restored),
            (e) => toastError(e, tr('되돌리지 못했습니다.')),
          );
        },
      });
      onclose();
    } catch (e) {
      toastError(e, tr('삭제하지 못했습니다.'));
    }
  }

  function onkeydown(e: KeyboardEvent): void {
    if (e.key === 'Escape' && !docked && !e.defaultPrevented && !showRevisions) {
      e.preventDefault();
      onclose();
    }
  }

  function focusIf(node: HTMLInputElement): void {
    if (focusTitle) {
      node.focus();
      node.select();
    }
  }
</script>

<svelte:window {onkeydown} />

<aside class="panel" class:docked aria-label={tr('속성')} tabindex="-1" bind:this={panelEl}>
  <header>
    <strong>{tr('속성')}</strong>
    {#if item}
      <span class="badge">{KIND_LABEL[item.kind]}</span>
    {/if}
    <span class="spacer"></span>
    <span class="save faint" aria-live="polite">
      {#if saving > 0}{tr('저장 중…')}{:else if savedAt}{tr('저장됨 {time}', { time: fmtDateTime(savedAt, zone).split(' ').pop() ?? '' })}{/if}
    </span>
    {#if !docked}<button class="btn ghost icon" onclick={onclose} aria-label={tr('속성 닫기')} title={tr('닫기 (Esc)')}><Icon name="close" /></button>{/if}
  </header>

  {#if error}
    <StateBox kind="error" {error} onretry={() => load(itemId)} />
  {:else if !item || !detail}
    <StateBox kind="loading" />
  {:else}
    <div class="form">
      {#if fieldError}<p class="alert" role="alert">{fieldError}</p>{/if}

      {#if item.kind !== 'day' && !brief}
        <label class="field">
          <span class="label">{tr('제목')}</span>
          <input
            class="input"
            bind:value={dTitle}
            bind:this={elTitle}
            use:arrowInput
            onblur={commitTitle}
            onkeydown={blurOnEnter}
            placeholder={tr('제목 없음')}
            use:focusIf
          />
        </label>
      {/if}

      {@render place?.()}

      {#if item.kind === 'entry'}
        {@const origin = originOf(item)}
        <div class="row wrap">
          <span class={`badge ${origin.cls}`} title={origin.title}>{origin.label}</span>
          <span class="badge">{SOURCE_LABEL[item.source]}</span>
          {#if item.facts}<span class="muted small">{tr('활동 {time}', { time: fmtMinutes(item.facts.active_minutes) })}</span>{/if}
        </div>
        {#if item.locked_fields.length > 0}
          <p class="hint">
            {origin.title}
            {#if item.source === 'claude_code'}
              <button
                class="linklike"
                title={tr('지금 내용은 그대로 두고, 이 세션에 다음 기록이 들어올 때부터 다시 자동으로 채웁니다')}
                onclick={() => patch({ locked_fields: [] })}>{tr('자동 갱신에 다시 맡기기')}</button
              >
            {/if}
          </p>
        {/if}
      {/if}

      {#if hasTime}
        <!-- A block is its time, so it has no 지우기; it is removed with 삭제. -->
        {@const clearable = item.kind !== 'block'}
        <div class="times">
          <div class="time-row">
            <label class="label" for="prop-start">{tr('시작')}</label>
            <input
              id="prop-start"
              class="input"
              type="datetime-local"
              bind:value={dStart}
              bind:this={elStart}
              onblur={commitTime}
              onkeydown={blurOnEnter}
            />
            {#if clearable && item.start_at}
              <button
                class="btn ghost small"
                onclick={() => clearTime('start')}
                aria-label={tr('시작 시간 지우기')}
                title={item.kind === 'task' && item.end_at ? tr('시작을 지우면 끝도 함께 지워지고 간트 차트에서 빠집니다') : tr('시작 시간을 비웁니다')}
                >{tr('지우기')}</button
              >
            {/if}
          </div>
          <div class="time-row">
            <label class="label" for="prop-end">{tr('끝')}</label>
            <input
              id="prop-end"
              class="input"
              type="datetime-local"
              bind:value={dEnd}
              bind:this={elEnd}
              onblur={commitTime}
              onkeydown={blurOnEnter}
            />
            {#if clearable && item.end_at}
              <button class="btn ghost small" onclick={() => clearTime('end')} aria-label={tr('끝 시간 지우기')} title={tr('끝 시간을 비웁니다')}>{tr('지우기')}</button>
            {/if}
          </div>
        </div>
        {#if timeNote}<p class="hint note" role="status">{timeNote}</p>{/if}
        <p class="hint">
          {item.kind === 'task' && !item.start_at
            ? tr('시간대 {zone} 기준 · 칸을 벗어나거나 Enter 를 누르면 저장됩니다 · 날짜를 넣으면 간트에 나타납니다', { zone })
            : tr('시간대 {zone} 기준 · 칸을 벗어나거나 Enter 를 누르면 저장됩니다', { zone })}
        </p>
      {/if}

      {#if item.kind === 'task'}
        <div class="two">
          <label class="field">
            <span class="label">{tr('상태')}</span>
            <select class="select" value={item.status ?? 'todo'} onchange={(e) => patch({ status: e.currentTarget.value })} title={tr('보드의 열과 같은 값입니다')}>
              {#each Object.entries(TASK_STATUS_LABEL) as [v, l] (v)}<option value={v}>{l}</option>{/each}
            </select>
          </label>
          <label class="field">
            <span class="label">{tr('진행률 {n}%', { n: dProgress })}</span>
            <input
              class="range"
              type="range"
              min="0"
              max="100"
              step="5"
              bind:value={dProgress}
              onchange={() => patch({ progress: Number(dProgress) })}
            />
          </label>
        </div>
      {/if}

      {#if item.kind !== 'task' && !brief}
        <!-- A task's 상태 above is this same value. -->
        <div class="field">
          <span class="label">{tr('진행 상태')} <span class="faint">{tr('(보드 · 태그와 별개)')}</span></span>
          <WorkStateControl variant="seg" value={item.work_state} onchange={(work_state) => patch({ work_state })} />
        </div>
      {/if}

      {#if item.kind === 'entry'}
        <label class="field">
          <span class="label">{tr('세션 기록')}</span>
          <select class="select" value={item.status ?? 'final'} onchange={(e) => patch({ status: e.currentTarget.value })}>
            {#each Object.entries(ENTRY_STATUS_LABEL) as [v, l] (v)}<option value={v}>{l}</option>{/each}
          </select>
        </label>
      {/if}

      <label class="field">
        <span class="label">{tr('프로젝트')}</span>
        <input
          class="input"
          list="ws-projects"
          bind:value={dProject}
          bind:this={elProject}
          onblur={commitProject}
          onkeydown={blurOnEnter}
          placeholder={tr('없음')}
          autocomplete="off"
        />
        <datalist id="ws-projects">
          {#each lookups.projects as p (p.name)}<option value={p.name}></option>{/each}
        </datalist>
      </label>

      {#if !brief}
        <div class="field">
          <label class="label" for="prop-tags">{tr('태그')}</label>
          <TagInput id="prop-tags" value={item.tags} onchange={(tags) => patch({ tags })} />
        </div>
      {/if}

      {#if item.kind === 'entry'}
        <label class="field">
          <span class="label">{tr('연결 태스크')}</span>
          <select class="select" value={loggedTask} onchange={(e) => setLoggedTask(e.currentTarget.value)} disabled={tasks === null}>
            <option value="">{tr('없음')}</option>
            {#each tasks ?? [] as t (t.id)}<option value={t.id}>{t.title || tr('(제목 없음)')}</option>{/each}
          </select>
          <span class="hint">{tr('연결하면 간트의 태스크 줄에 이 세션과 실제 시간이 보입니다.')}</span>
        </label>
      {/if}

      {#if item.kind === 'block'}
        <label class="field">
          <span class="label">{tr('연결 태스크')}</span>
          <select
            class="select"
            value={item.parent_id ?? ''}
            onchange={(e) => patch({ parent_id: e.currentTarget.value || null })}
            disabled={tasks === null}
          >
            <option value="">{tr('없음')}</option>
            {#each tasks ?? [] as t (t.id)}<option value={t.id}>{t.title || tr('(제목 없음)')}</option>{/each}
          </select>
        </label>
      {/if}

      {#if item.kind === 'task'}
        <label class="field">
          <span class="label">{tr('상위 태스크')}</span>
          <select
            class="select"
            value={item.parent_id ?? ''}
            onchange={(e) => patch({ parent_id: e.currentTarget.value || null })}
            disabled={tasks === null}
          >
            <option value="">{tr('없음 (최상위)')}</option>
            {#each (tasks ?? []).filter((t) => t.id !== item.id) as t (t.id)}
              <option value={t.id}>{t.title || tr('(제목 없음)')}</option>
            {/each}
          </select>
        </label>

        <div class="field">
          <span class="label">{tr('선행 태스크')} <span class="faint">{tr('(끝나야 이 태스크를 시작)')}</span></span>
          {#if deps.length === 0}
            <span class="hint">{tr('없음')}</span>
          {:else}
            <ul class="deps">
              {#each deps as d (d)}
                <li>
                  <Icon name="link" size={12} />
                  <span class="grow">{taskTitle(d)}</span>
                  <button class="btn ghost icon small" onclick={() => removeDep(d)} aria-label={tr('선행 태스크 {title} 연결 끊기', { title: taskTitle(d) })}>
                    <Icon name="close" size={12} />
                  </button>
                </li>
              {/each}
            </ul>
          {/if}
          <div class="row">
            <select class="select" bind:value={newDep} aria-label={tr('선행 태스크 추가')} disabled={tasks === null}>
              <option value="">{tr('선행 태스크 고르기…')}</option>
              {#each (tasks ?? []).filter((t) => t.id !== item.id && !deps.includes(t.id)) as t (t.id)}
                <option value={t.id}>{t.title || tr('(제목 없음)')}</option>
              {/each}
            </select>
            <button class="btn" onclick={addDep} disabled={!newDep}>{tr('추가')}</button>
          </div>
        </div>
      {/if}

      {#if linkError}<p class="alert" role="alert">{linkError}</p>{/if}

      {#if item.kind === 'task' && ganttTask}
        <section class="actual">
          <div class="row">
            <span class="label">{tr('실제 작업')}</span>
            <span class="badge auto">{fmtMinutes(ganttTask.actual_minutes)}</span>
          </div>
          {#if ganttTask.entries.length === 0}
            <span class="hint">{tr('연결된 세션이 없습니다. 일지 칸의 속성에서 이 태스크를 연결하세요.')}</span>
          {:else}
            <ul class="sessions">
              {#each ganttTask.entries as e (e.id)}
                <li>
                  <a
                    class="mono"
                    href={e.local_date ? `/journal/${e.local_date}?item=${encodeURIComponent(e.id)}` : '/journal'}
                    >{fmtDateTime(e.start_at, zone) || tr('일지')}</a
                  >
                  <span class="grow"><TitleText text={e.title || tr('(제목 없음)')} /></span>
                  <span class="muted">{fmtMinutes(e.active_minutes)}</span>
                </li>
              {/each}
            </ul>
          {/if}
        </section>
      {/if}

      <dl class="stamps">
        {#if hasTime && item.start_at}
          <div><dt>{tr('시간')}</dt><dd class="mono">{fmtDateTime(item.start_at, zone)} {item.end_at ? `→ ${fmtTimeRange(null, item.end_at, zone)}` : ''}</dd></div>
        {/if}
        <div><dt>{tr('만든 때')}</dt><dd class="mono">{fmtDateTime(item.created_at, zone)}</dd></div>
        <div><dt>{tr('고친 때')}</dt><dd class="mono">{fmtDateTime(item.updated_at, zone)}</dd></div>
      </dl>

      <div class="row wrap actions">
        {#if item.kind !== 'day' && router.route.name !== VIEW_OF[item.kind].route}
          <a class="btn" href={itemHref(item)}><Icon name="open" size={13} />{OPEN_IN[item.kind]}</a>
        {/if}
        {#if !brief}<button class="btn" onclick={() => (showRevisions = true)}><Icon name="history" size={13} />{tr('이력')}</button>{/if}
        <span class="spacer"></span>
        {#if confirmDelete}
          <span class="muted small">{tr('삭제할까요?')}</span>
          <button class="btn danger" onclick={remove}>{tr('삭제')}</button>
          <button class="btn ghost" onclick={() => (confirmDelete = false)}>{tr('취소')}</button>
        {:else}
          <button class="btn ghost danger" onclick={() => (confirmDelete = true)}><Icon name="trash" size={13} />{tr('삭제')}</button>
        {/if}
      </div>
    </div>
  {/if}
</aside>

{#if showRevisions && item}
  <RevisionsDialog
    itemId={item.id}
    onclose={() => (showRevisions = false)}
    onrestored={(restored) => {
      if (detail) detail.item = restored;
      syncDrafts(restored);
      onchange?.(restored);
      toast(tr('이전 상태로 복원했습니다.'));
    }}
  />
{/if}

<style>
  .panel {
    position: fixed;
    top: 0;
    right: 0;
    bottom: 0;
    z-index: 40;
    display: flex;
    flex-direction: column;
    width: min(var(--panel-w), 100vw);
    padding: env(safe-area-inset-top) env(safe-area-inset-right) env(safe-area-inset-bottom) 0;
    border-left: 1px solid var(--border-strong);
    background: var(--surface);
    box-shadow: var(--shadow);
  }
  .panel.docked {
    position: static;
    padding: 0;
    z-index: auto;
    width: 300px;
    min-width: 0;
    min-height: 0;
    box-shadow: none;
    border-left-color: var(--border);
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 48px;
    padding: 0 8px 0 14px;
    border-bottom: 1px solid var(--border);
  }
  .save {
    font-size: 12px;
  }
  .form {
    display: grid;
    align-content: start;
    gap: 12px;
    padding: 14px;
    overflow: auto;
  }
  .two {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: 8px;
  }
  .panel:focus-visible {
    /* The panel touches three edges of the window; keep the ring inside it. */
    outline-offset: -2px;
  }
  .times {
    display: grid;
    gap: 6px;
  }
  .time-row {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .time-row .label {
    flex: none;
    width: 26px;
  }
  .time-row .input {
    flex: 1;
    min-width: 0;
  }
  .hint.note {
    color: var(--warn);
  }
  .hint {
    font-size: 12px;
    color: var(--text-3);
  }
  .linklike {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }
  .small {
    font-size: 12px;
  }
  .alert {
    padding: 6px 10px;
    border: 1px solid var(--fail);
    border-radius: var(--radius-sm);
    background: var(--fail-soft);
    font-size: 12.5px;
  }
  .range {
    width: 100%;
    height: 30px;
    accent-color: var(--accent);
  }
  .deps,
  .sessions {
    display: grid;
    gap: 2px;
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: 13px;
  }
  .deps li,
  .sessions li {
    display: flex;
    align-items: center;
    gap: 6px;
    min-height: 26px;
    padding: 0 2px 0 6px;
    border-radius: var(--radius-sm);
    background: var(--surface-2);
  }
  .sessions li {
    padding: 2px 6px;
    font-size: 12.5px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .actual {
    display: grid;
    gap: 6px;
    padding-top: 10px;
    border-top: 1px solid var(--border);
  }
  .stamps {
    display: grid;
    gap: 2px;
    margin: 0;
    padding-top: 10px;
    border-top: 1px solid var(--border);
    font-size: 12px;
  }
  .stamps div {
    display: flex;
    gap: 8px;
  }
  .stamps dt {
    width: 52px;
    color: var(--text-3);
  }
  .stamps dd {
    margin: 0;
    color: var(--text-2);
  }
  .actions {
    padding-top: 2px;
  }
  .actions a.btn {
    text-decoration: none;
  }
</style>
