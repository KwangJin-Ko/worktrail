<script lang="ts">
  import TitleText from './TitleText.svelte';
  // One journal entry. Collapsed (the default) it is two lines: time, project, title and badges,
  // then one line from the body. Opened it shows the narrative (editable) and, behind a disclosure,
  // the machine-recorded facts.
  import { untrack } from 'svelte';
  import { ApiError, api } from '../lib/api';
  import type { Item, WorkState } from '../lib/types';
  import { bodyForDisplay, entryOutline } from '../lib/entry-summary';
  import { WORK_STATE_LABEL, originOf, codeOf } from '../lib/labels';
  import { fmtMinutes, fmtTimeRange } from '../lib/time';
  import { arrowInput } from '../lib/arrows';
  import { toast, toastError, tz } from '../lib/stores.svelte';
  import EditorPane from './EditorPane.svelte';
  import FactsPanel from './FactsPanel.svelte';
  import Icon from './Icon.svelte';
  import MarkdownView from './MarkdownView.svelte';
  import ProjectChip from './ProjectChip.svelte';
  import WorkStateControl from './WorkStateControl.svelte';
  import { tr } from '../lib/i18n';
  import { handedOverBy, senderName } from '../lib/delivered';

  /** A session without an end record still counts as running this long after its last activity. */
  const LIVE_WINDOW_MS = 30 * 60_000;

  let {
    entry,
    onupdate,
    onproperties,
    onhistory,
    open = false,
    ontoggle,
    isNew = false,
    ondiscard,
    startEditing = false,
    highlighted = false,
  }: {
    entry: Item;
    onupdate: (item: Item) => void;
    onproperties: (id: string) => void;
    onhistory: (id: string) => void;
    /** Whether the card shows its body. The day view owns this so it can open or close all cards. */
    open?: boolean;
    ontoggle?: (open: boolean) => void;
    /** A card that is not on the server yet: the first save creates it, cancelling leaves nothing behind. */
    isNew?: boolean;
    ondiscard?: () => void;
    startEditing?: boolean;
    highlighted?: boolean;
  } = $props();

  let editing = $state(false);
  let draft = $state('');
  let draftTitle = $state('');
  let saving = $state(false);
  let showPending = $state(false);
  let merging = $state(false);
  let dismissing = $state(false);
  let conflict = $state<Item | null>(null);
  let el: HTMLElement | undefined = $state();
  let pane = $state<{ flush: () => void } | null>(null);
  let titleInput: HTMLInputElement | undefined = $state();

  const zone = $derived(tz());
  const origin = $derived(originOf(entry));
  const facts = $derived(entry.facts);
  const handover = $derived(handedOverBy(facts));
  const shown = $derived(open || editing || isNew);
  const outline = $derived(entryOutline(entry.body_md, entry.title));
  const displayBody = $derived(bodyForDisplay(entry.body_md, entry.title));
  const minutes = $derived(
    facts
      ? facts.active_minutes
      : entry.start_at && entry.end_at
        ? Math.round((Date.parse(entry.end_at) - Date.parse(entry.start_at)) / 60000)
        : null,
  );
  const factsSummary = $derived.by(() => {
    if (!facts) return '';
    const parts: string[] = [];
    if (facts.files.length) parts.push(tr('파일 {n}', { n: facts.files.length }));
    if (facts.commands.length) parts.push(tr('명령 {n}', { n: facts.commands.length }));
    if (facts.tests.length) parts.push(tr('테스트 {n}', { n: facts.tests.length }));
    if (facts.git.commits.length) parts.push(tr('커밋 {n}', { n: facts.git.commits.length }));
    if (facts.prompts.length) parts.push(tr('프롬프트 {n}', { n: facts.prompts.length }));
    return parts.join(' · ');
  });
  const testState = $derived.by(() => {
    if (!facts || facts.tests.length === 0) return null;
    const last = facts.tests[facts.tests.length - 1];
    return last.status;
  });
  /** 'live' = still running; 'stale' = no end record but quiet for a while. */
  const liveState = $derived.by(() => {
    if (entry.status !== 'live') return null;
    const last = Date.parse(entry.end_at ?? entry.start_at ?? '');
    return Number.isFinite(last) && Date.now() - last > LIVE_WINDOW_MS ? 'stale' : 'live';
  });

  function beginEdit(): void {
    draft = entry.body_md;
    draftTitle = entry.title;
    conflict = null;
    editing = true;
  }
  function cancelEdit(): void {
    editing = false;
    if (isNew) ondiscard?.();
  }

  // Open the editor once for a new card; cancelling must not reopen it.
  let autoStarted = false;
  $effect(() => {
    if ((startEditing || isNew) && !autoStarted) {
      autoStarted = true;
      untrack(beginEdit);
    }
  });
  $effect(() => {
    if (isNew && titleInput) titleInput.focus();
  });

  $effect(() => {
    if (highlighted && el) el.scrollIntoView({ block: 'start', behavior: 'auto' });
  });

  async function save(force = false): Promise<void> {
    if (saving) return;
    pane?.flush();
    if (isNew) return create();
    const patch: { title?: string; body_md?: string } = {};
    if (draft !== entry.body_md) patch.body_md = draft.normalize('NFC');
    if (draftTitle !== entry.title) patch.title = draftTitle.normalize('NFC');
    if (Object.keys(patch).length === 0) {
      editing = false;
      return;
    }
    saving = true;
    try {
      const updated = await api.patchItem(entry.id, patch, force && conflict ? conflict.updated_at : entry.updated_at);
      onupdate(updated);
      conflict = null;
      editing = false;
    } catch (e) {
      if (e instanceof ApiError && e.code === 'conflict' && e.current) conflict = e.current;
      else toastError(e, tr('저장하지 못했습니다.'));
    } finally {
      saving = false;
    }
  }

  /** First save of a new card. Nothing typed means nothing to keep. */
  async function create(): Promise<void> {
    const title = draftTitle.normalize('NFC').trim();
    const body = draft.normalize('NFC');
    if (!title && !body.trim()) {
      cancelEdit();
      return;
    }
    saving = true;
    try {
      const created = await api.createItem({
        kind: 'entry',
        title,
        body_md: body,
        local_date: entry.local_date,
        start_at: entry.start_at,
        status: 'final',
        source: 'manual',
      });
      editing = false;
      onupdate(created);
    } catch (e) {
      toastError(e, tr('새 칸을 저장하지 못했습니다.'));
    } finally {
      saving = false;
    }
  }

  function takeServerVersion(): void {
    if (!conflict) return;
    onupdate(conflict);
    draft = conflict.body_md;
    draftTitle = conflict.title;
    conflict = null;
  }

  async function merge(): Promise<void> {
    if (merging) return;
    merging = true;
    try {
      onupdate(await api.mergePending(entry.id));
      showPending = false;
      toast(tr('새 활동을 본문 아래에 합쳤습니다.'));
    } catch (e) {
      toastError(e, tr('합치지 못했습니다.'));
    } finally {
      merging = false;
    }
  }

  async function dismissPending(): Promise<void> {
    if (dismissing) return;
    if (!confirm(tr('따로 보관한 새 활동 서술을 버릴까요?\n직접 고친 본문과 사실 기록은 그대로 남습니다.'))) return;
    dismissing = true;
    try {
      onupdate(await api.patchItem(entry.id, { pending_md: null }, entry.updated_at));
      showPending = false;
    } catch (e) {
      toastError(e, tr('버리지 못했습니다.'));
    } finally {
      dismissing = false;
    }
  }

  /** Progress state (board column). One field, so no If-Match: it must not trip over a running session. */
  let stateSaving = $state(false);
  async function setWorkState(state: WorkState | null): Promise<void> {
    if (stateSaving || isNew) return;
    stateSaving = true;
    try {
      onupdate(await api.patchItem(entry.id, { work_state: state }));
    } catch (e) {
      toastError(e, tr('진행 상태를 바꾸지 못했습니다.'));
    } finally {
      stateSaving = false;
    }
  }

  function titleKeydown(e: KeyboardEvent): void {
    if (e.isComposing || e.keyCode === 229) return;
    if ((e.ctrlKey || e.metaKey) && (e.key === 'Enter' || e.key === 's')) {
      e.preventDefault();
      void save();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      cancelEdit();
    }
  }
</script>

<article
  class="card"
  class:open={shown}
  class:trivial={entry.status === 'trivial'}
  class:highlighted
  class:new={isNew}
  id={`entry-${entry.id}`}
  bind:this={el}
>
  <header>
    {#if editing}
      <div class="edit-head">
        <span class="time mono">{fmtTimeRange(entry.start_at, entry.end_at, zone) || tr('시간 없음')}</span>
        <input
          class="input title-input"
          bind:value={draftTitle}
          bind:this={titleInput}
          onkeydown={titleKeydown}
          use:arrowInput
          placeholder={tr('제목')}
          aria-label={tr('제목')}
        />
        {#if isNew}<span class="badge">{tr('새 칸 · 저장 전')}</span>{/if}
      </div>
    {:else}
      <h3>
        <button
          class="head"
          aria-expanded={shown}
          aria-controls={`entry-body-${entry.id}`}
          onclick={() => ontoggle?.(!shown)}
          title={shown ? tr('접기') : tr('펼치기')}
        >
          <span class="twisty" aria-hidden="true"><Icon name={shown ? 'down' : 'right'} size={11} /></span>
          <span class="time mono">{fmtTimeRange(entry.start_at, entry.end_at, zone) || tr('시간 없음')}</span>
          {#if entry.project}<ProjectChip name={entry.project} nested />{/if}
          {#if codeOf(entry)}<span class="code">{codeOf(entry)}</span>{/if}
          <span class="title"><TitleText text={entry.title || tr('(제목 없음)')} /></span>
          <!-- Only what sets this card apart; what holds for nearly every card is in the opened one. -->
          <span class="badges">
            {#if entry.work_state}
              <span class={`wstate s-${entry.work_state}`} title={tr('진행 상태 (보드)')}>{WORK_STATE_LABEL[entry.work_state]}</span>
            {/if}
            {#if handover}
              <span class="badge" title={tr('이 세션은 다른 세션이 시작시키며 일을 맡겼습니다. 제목은 맡긴 내용입니다.')}>
                {handover.name ? tr('맡김 · {name}', { name: senderName(handover.name) }) : tr('다른 세션이 맡김')}
              </span>
            {/if}
            {#if entry.pending_md}<span class="badge warn" title={tr('직접 고친 뒤에 기록된 새 활동이 따로 보관되어 있습니다')}>{tr('새 활동')}</span>{/if}
            {#if liveState === 'live'}
              <span class="badge warn" title={tr('세션이 아직 끝나지 않았습니다')}>{tr('세션 진행 중')}</span>
            {/if}
            {#if testState === 'failed'}<span class="badge fail" title={tr('마지막 테스트 실행 (도구 출력 기준)')}>{tr('테스트 실패')}</span>{/if}
            {#if origin.cls !== 'auto'}<span class={`badge ${origin.cls}`} title={origin.title}>{origin.label}</span>{/if}
          </span>
        </button>
      </h3>
      {#if !shown}
        <p class="oneline">
          {#if outline.line}<span class="line">{outline.line}</span>{:else if !entry.body_md.trim()}<span class="line faint">{tr('본문 없음')}</span>{/if}
          {#if outline.remaining > 0}<span class="todo">{tr('남은 일 {n}', { n: outline.remaining })}</span>{/if}
        </p>
        {#if !entry.work_state && !isNew}
          <button class="btn small to-board" onclick={() => setWorkState('todo')} disabled={stateSaving} title={tr('진행 상태를 ‘대기’ 로 두어 보드에 올립니다')}>
            <Icon name="board" size={12} />{tr('보드에 올리기')}
          </button>
        {/if}
      {/if}
    {/if}
  </header>

  {#if shown}
    <div class="detail" id={`entry-body-${entry.id}`}>
      {#if !editing}
        <div class="meta">
          {#if minutes !== null}<span class="muted">{facts ? tr('활동 {time}', { time: fmtMinutes(minutes) }) : fmtMinutes(minutes)}</span>{/if}
          {#if origin.cls === 'auto'}<span class="faint" title={origin.title}>{origin.label}</span>{/if}
          {#if facts && !facts.has_narrative}
            <span class="faint" title={tr('세션이 서술을 남기지 않아 마지막 답변으로 본문을 만들었습니다')}>{tr('서술 없음')}</span>
          {/if}
          {#if liveState === 'stale'}
            <span class="faint" title={tr('세션 종료가 기록되지 않았습니다 (마지막 활동 이후 30분 이상 지남)')}>{tr('종료 기록 없음')}</span>
          {/if}
          {#if testState === 'passed' || testState === 'unknown'}
            <span class="faint" title={tr('마지막 테스트 실행 (도구 출력 기준)')}>{testState === 'passed' ? tr('테스트 통과') : tr('테스트 알 수 없음')}</span>
          {/if}
          {#each entry.tags as t (t)}<span class="chip tag">{t}</span>{/each}
          <span class="spacer"></span>
          <WorkStateControl value={entry.work_state} onchange={setWorkState} disabled={stateSaving} />
          <span class="tools">
            {#if !entry.work_state}
              <button class="btn ghost small" onclick={() => setWorkState('todo')} disabled={stateSaving} title={tr('진행 상태를 ‘대기’ 로 두어 보드에 올립니다')}>
                <Icon name="board" size={13} />{tr('보드에 올리기')}
              </button>
            {/if}
            <button class="btn ghost small" onclick={beginEdit} title={tr('본문 편집')}><Icon name="edit" size={13} />{tr('편집')}</button>
            <button class="btn ghost small" onclick={() => onproperties(entry.id)} title={tr('시간, 태그, 프로젝트, 연결 태스크')}>
              <Icon name="props" size={13} />{tr('속성')}
            </button>
            <button class="btn ghost small" onclick={() => onhistory(entry.id)} title={tr('수정 이력과 복원')}>
              <Icon name="history" size={13} />{tr('이력')}
            </button>
          </span>
        </div>
      {/if}

      {#if entry.pending_md}
        <div class="pending" role="status">
          <div class="row wrap">
            <strong>{tr('수정 이후 새 활동')}</strong>
            <span class="muted">{tr('직접 고친 본문은 그대로 두고, 그 뒤에 기록된 내용을 따로 보관했습니다.')}</span>
            <span class="spacer"></span>
            <button class="btn small" aria-expanded={showPending} onclick={() => (showPending = !showPending)}>
              {showPending ? tr('접기') : tr('내용 보기')}
            </button>
            <button class="btn small" onclick={dismissPending} disabled={dismissing} title={tr('보관한 새 서술을 지웁니다. 본문과 사실 기록은 그대로입니다.')}>{tr('버리기')}</button>
            <button class="btn small primary" onclick={merge} disabled={merging}><Icon name="merge" size={12} />{tr('합치기')}</button>
          </div>
          {#if showPending}
            <div class="pending-body"><MarkdownView source={entry.pending_md} compact /></div>
          {/if}
        </div>
      {/if}

      {#if editing}
        {#if conflict}
          <div class="conflict" role="alert">
            <span>{tr('편집하는 동안 이 칸이 다른 곳에서 바뀌었습니다.')}</span>
            <button class="btn small" onclick={takeServerVersion}>{tr('바뀐 내용 불러오기')}</button>
            <button class="btn small" onclick={() => save(true)}>{tr('내 내용으로 덮어쓰기')}</button>
          </div>
        {/if}
        <div class="editor">
          <EditorPane
            bind:this={pane}
            value={draft}
            onchange={(v) => (draft = v)}
            onsave={() => save()}
            oncancel={cancelEdit}
            storageKey="worktrail.editor.entry"
            ariaLabel={tr('칸 본문')}
            placeholder={tr('무엇을 했는지 쓰세요. ## 제목, - 목록, [ ] 할 일처럼 입력하면 바로 서식이 됩니다.')}
            autofocus={!isNew}
          >
            {#snippet actions()}
              <span class="faint hint"><kbd>Ctrl</kbd> <kbd>Enter</kbd> {tr('저장')} · <kbd>Esc</kbd> {tr('취소')}</span>
              <button class="btn small" onclick={cancelEdit} disabled={saving}>{tr('취소')}</button>
              <button class="btn small primary" onclick={() => save()} disabled={saving}>{saving ? tr('저장 중…') : tr('저장')}</button>
            {/snippet}
          </EditorPane>
        </div>
        {#if isNew}
          <p class="lock-note faint">{tr('저장하기 전에는 서버에 아무것도 만들지 않습니다. 제목과 본문이 모두 비어 있으면 저장해도 칸이 생기지 않습니다.')}</p>
        {:else if entry.source === 'claude_code' && !entry.locked_fields.includes('body_md')}
          <p class="lock-note faint">{tr('저장하면 이 칸의 본문은 자동 갱신에서 빠지고, 이후 활동은 따로 보관됩니다.')}</p>
        {/if}
      {:else if displayBody.trim()}
        <div class="body"><MarkdownView source={displayBody} compact /></div>
      {:else if !entry.body_md.trim()}
        <div class="body faint">{tr('본문이 없습니다.')} <button class="linklike" onclick={beginEdit}>{tr('쓰기')}</button></div>
      {/if}

      {#if facts && !editing}
        <details class="factbox">
          <summary>
            <span class="lead">{tr('사실')}</span>
            <span class="muted">{factsSummary || tr('기록된 활동 없음')}</span>
          </summary>
          <FactsPanel {facts} />
        </details>
      {/if}
    </div>
  {/if}
</article>

<style>
  .card {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    scroll-margin-top: 12px;
  }
  .card.highlighted,
  .card.new {
    border-color: var(--accent);
    box-shadow: 0 0 0 2px var(--accent-soft);
  }
  .card.trivial {
    background: transparent;
    border-style: dashed;
  }
  header {
    position: relative;
  }
  /* Collapsed card: the board action shows only while the card is pointed at or holds focus. */
  .to-board {
    position: absolute;
    right: 10px;
    bottom: 6px;
    opacity: 0;
    color: var(--text-2);
  }
  .card:hover .to-board,
  .to-board:focus-visible {
    opacity: 1;
  }
  /* Without a pointer it would lie over the text for good: there it is in the opened card. */
  @media (hover: none) {
    .to-board {
      display: none;
    }
  }
  .badges .wstate {
    margin-right: 2px;
  }
  h3 {
    font-size: inherit;
    font-weight: inherit;
  }
  .head {
    display: flex;
    align-items: baseline;
    gap: 8px;
    width: 100%;
    padding: 9px 12px 2px 8px;
    border: 0;
    border-radius: var(--radius) var(--radius) 0 0;
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .card:not(.open) .head {
    padding-bottom: 0;
  }
  .head:hover .title {
    text-decoration: underline;
    text-decoration-color: var(--border-strong);
    text-underline-offset: 3px;
  }
  .twisty {
    flex: none;
    align-self: center;
    display: grid;
    place-items: center;
    width: 14px;
    color: var(--text-3);
  }
  .time {
    flex: none;
    min-width: 88px;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-2);
    font-variant-numeric: tabular-nums;
  }
  .head :global(.chip) {
    flex: none;
    align-self: center;
  }
  .title {
    flex: 1;
    min-width: 0;
    font-size: 15px;
    font-weight: 700;
    line-height: 1.4;
    letter-spacing: -0.01em;
  }
  .badges {
    flex: none;
    align-self: center;
    display: inline-flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 4px;
    max-width: 46%;
  }
  .oneline {
    display: flex;
    align-items: baseline;
    gap: 8px;
    /* under the title: twisty + gap + time + gap */
    margin: 0;
    padding: 1px 12px 9px 126px;
    font-size: 13px;
    color: var(--text-2);
  }
  .oneline .line {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .oneline .todo {
    flex: none;
    font-size: 12px;
    color: var(--warn);
    white-space: nowrap;
  }
  .oneline:empty {
    padding-bottom: 7px;
  }
  .edit-head {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 14px 0;
  }
  .title-input {
    flex: 1;
    font-size: 14.5px;
    font-weight: 600;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 10px;
    padding: 2px 10px 0 30px;
    font-size: 12.5px;
  }
  .tools {
    display: inline-flex;
    gap: 2px;
  }
  .tools .btn {
    color: var(--text-2);
  }
  .tools .btn:hover {
    color: var(--text);
  }
  .body {
    padding: 6px 14px 12px 30px;
  }
  .pending {
    margin: 8px 14px 2px 30px;
    padding: 8px 10px;
    border: 1px solid var(--warn);
    border-radius: var(--radius-sm);
    background: var(--warn-soft);
    font-size: 12.5px;
  }
  .pending-body {
    margin-top: 8px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--surface);
  }
  .conflict {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    margin: 8px 14px 0;
    padding: 6px 10px;
    border: 1px solid var(--fail);
    border-radius: var(--radius-sm);
    background: var(--fail-soft);
    font-size: 12.5px;
  }
  .editor {
    height: min(60vh, 460px);
    margin: 8px 14px 6px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    overflow: hidden;
  }
  .hint {
    font-size: 12px;
  }
  .lock-note {
    margin: 0 14px 10px;
    font-size: 12px;
  }
  .linklike {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    text-decoration: underline;
    cursor: pointer;
  }
  .factbox {
    border-top: 1px solid var(--border);
  }
  summary {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 14px;
    font-size: 12.5px;
    cursor: pointer;
    list-style: none;
    user-select: none;
  }
  summary::-webkit-details-marker {
    display: none;
  }
  summary::before {
    content: "";
    width: 0;
    height: 0;
    border-left: 5px solid var(--text-3);
    border-top: 4px solid transparent;
    border-bottom: 4px solid transparent;
    transition: transform 0.12s;
  }
  details[open] > summary::before {
    transform: rotate(90deg);
  }
  summary:hover {
    background: var(--surface-2);
  }
  .lead {
    font-weight: 700;
    color: var(--text-2);
  }
  details[open] > summary {
    border-bottom: 1px solid var(--border);
  }
  @media (max-width: 760px) {
    .head {
      flex-wrap: wrap;
    }
    .title {
      flex-basis: 100%;
      order: 3;
      padding-left: 22px;
    }
    .badges {
      max-width: none;
      margin-left: auto;
    }
    .oneline {
      padding-left: 30px;
    }
    .meta,
    .body {
      padding-left: 14px;
    }
    .pending {
      margin-left: 14px;
    }
  }
</style>
