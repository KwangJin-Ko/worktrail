<script lang="ts" module>
  // Rename is hidden for the rest of the visit once a server answered that it has no such route.
  let renameUnsupported = $state(false);
</script>

<script lang="ts">
  import TitleText from '../components/TitleText.svelte';
  import { APP_NAME } from '../lib/brand';
  import { isKorean, tr } from '../lib/i18n';
  // One project: what was done here and how. The note on top, then the sessions (newest first) as a
  // timeline; each session opens into its days. Beside it: the board counts, the project's tasks and
  // documents, and the files that were edited most.
  import { ApiError, api } from '../lib/api';
  import type { ItemLite, ProjectDetail, SessionSummary, WorkState } from '../lib/types';
  import { BOARD_KIND_LABEL, KIND_LABEL, WORK_STATES, WORK_STATE_LABEL, itemHref, codeOf } from '../lib/labels';
  import {
    CAPTURE_LABEL, boardHref, dayTitle, factChips, periodText, projectHref, projectLabel, sessionPeriod, shortPath,
  } from '../lib/projects';
  import { fmtDateShort, fmtMinutes, fmtTimeRange, toWall } from '../lib/time';
  import { navigate } from '../lib/router.svelte';
  import { editorPrefs } from '../lib/editor-mode.svelte';
  import { loadLookups, lookups, toast, toastError, tz } from '../lib/stores.svelte';
  import EditorPane from '../components/EditorPane.svelte';
  import Icon from '../components/Icon.svelte';
  import MarkdownView from '../components/MarkdownView.svelte';
  import StateBox from '../components/StateBox.svelte';
  import WorkStateControl from '../components/WorkStateControl.svelte';

  let { name }: { name: string } = $props();

  const NOTE_PLACEHOLDER = tr('이 프로젝트가 무엇이고 지금 어디까지 왔는지 적어 두세요');
  // The section name is plural in English; the same Korean word is the singular field label elsewhere.
  const PROJECTS_TITLE = isKorean ? '프로젝트' : 'Projects';
  // The words around a value that is set in bold.
  const sessionsParts = tr('{n} 세션').split('{n}');
  const entriesParts = tr('{n} 일지 칸').split('{n}');
  const activeParts = tr('활동 {time}').split('{time}');
  const FILES_SHOWN = 8;

  let data = $state<ProjectDetail | null>(null);
  let error = $state<unknown>(null);
  let reloadTick = $state(0);
  let openSessions = $state<Record<string, boolean>>({});
  let allFiles = $state(false);

  let noteDraft = $state('');
  let noteEditing = $state<boolean | { x: number; y: number }>(false);
  let noteSaving = $state(false);

  let renaming = $state(false);
  let renameTo = $state('');
  let renameBusy = $state(false);
  let renameDialog = $state<HTMLDialogElement>();
  let hideBusy = $state(false);

  async function setHidden(hidden: boolean): Promise<void> {
    if (hideBusy || !data) return;
    hideBusy = true;
    try {
      const project = await api.setProjectHidden(name, hidden);
      data = { ...data, project: { ...data.project, hidden: project.hidden } };
      toast(hidden ? tr('숨겼습니다. 일지·보드·타임테이블·간트·검색에 나오지 않습니다.') : tr('다시 보이게 했습니다.'));
    } catch (e) {
      toastError(e, tr('바꾸지 못했습니다.'));
    } finally {
      hideBusy = false;
    }
  }

  const zone = $derived(tz());
  const nowYear = $derived(toWall(Date.now(), zone).y);
  const label = $derived(projectLabel(name));

  $effect(() => {
    const n = name;
    void reloadTick;
    const ctl = new AbortController();
    error = null;
    api.project(n, ctl.signal).then(
      (res) => {
        const first = data === null;
        data = res;
        noteDraft = res.note?.body_md ?? '';
        // The latest session starts open: that is where the work is.
        if (first && res.sessions[0]) openSessions[res.sessions[0].session_id] = true;
      },
      (e) => {
        if (!ctl.signal.aborted) error = e;
      },
    );
    return () => ctl.abort();
  });
  $effect(() => {
    document.title = `${label} · ${PROJECTS_TITLE} · ${APP_NAME}`;
  });

  const p = $derived(data?.project ?? null);
  const boardTotal = $derived(p ? WORK_STATES.reduce((s, st) => s + (p.work_states?.[st] ?? 0), 0) : 0);
  const maxEdits = $derived(Math.max(1, ...(data?.top_files ?? []).map((f) => f.edits)));
  const files = $derived(allFiles ? (data?.top_files ?? []) : (data?.top_files ?? []).slice(0, FILES_SHOWN));
  const others = $derived((data?.items ?? []).filter((i) => i.kind !== 'entry'));
  const handEntries = $derived((data?.items ?? []).filter((i) => i.kind === 'entry'));
  const sessionTitle = (s: SessionSummary) => s.title || s.entries[0]?.title || tr('제목 없는 세션');

  // ---- note ----
  function preloadNoteEditor(): void {
    if (editorPrefs.mode === 'wysiwyg') void import('../components/WysiwygEditor.svelte');
  }
  async function saveNote(): Promise<void> {
    if (!data || noteSaving) return;
    const text = noteDraft.normalize('NFC');
    const current = data.note?.body_md ?? '';
    if (text === current) return;
    noteSaving = true;
    try {
      if (data.note) data.note = await api.patchItem(data.note.id, { body_md: text }, data.note.updated_at);
      else if (text.trim()) data.note = await api.putProjectNote(name, text);
    } catch (e) {
      if (e instanceof ApiError && e.code === 'conflict' && e.current) {
        data.note = e.current;
        toast(tr('메모가 다른 곳에서 먼저 바뀌었습니다. 입력한 내용은 그대로 두었으니 확인 후 다시 저장하세요.'), 'error');
      } else toastError(e, tr('프로젝트 메모를 저장하지 못했습니다.'));
    } finally {
      noteSaving = false;
    }
  }

  // ---- progress state of an entry or item, in place ----
  async function setState(item: ItemLite, state: WorkState | null): Promise<void> {
    const before = item.work_state;
    try {
      const saved = await api.patchItem(item.id, { work_state: state });
      item.work_state = saved.work_state;
      item.work_state_at = saved.work_state_at;
      item.status = saved.status;
      item.updated_at = saved.updated_at;
      if (p) {
        if (before) p.work_states[before] -= 1;
        if (saved.work_state) p.work_states[saved.work_state] += 1;
      }
    } catch (e) {
      toastError(e, tr('진행 상태를 바꾸지 못했습니다.'));
    }
  }

  // ---- rename / merge ----
  const target = $derived(renameTo.normalize('NFC').trim());
  const mergeInto = $derived(target !== '' && target !== name && lookups.projects.some((x) => x.name === target));
  function openRename(): void {
    renameTo = name;
    renaming = true;
    void loadLookups();
  }
  $effect(() => {
    if (renaming && renameDialog && !renameDialog.open) renameDialog.showModal();
  });
  async function submitRename(): Promise<void> {
    if (!target || target === name || renameBusy) return;
    renameBusy = true;
    try {
      await api.renameProject(name, target);
      renaming = false;
      void loadLookups(true);
      toast(mergeInto ? tr('‘{from}’ 을 ‘{target}’ 에 합쳤습니다.', { from: name, target }) : tr('프로젝트 이름을 ‘{target}’ 로 바꿨습니다.', { target }));
      navigate(projectHref(target), { replace: true });
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) {
        renameUnsupported = true;
        renaming = false;
        toast(tr('이 서버에서는 프로젝트 이름을 바꿀 수 없습니다.'), 'error');
      } else toastError(e, tr('이름을 바꾸지 못했습니다.'));
    } finally {
      renameBusy = false;
    }
  }
</script>

<div class="view">
  <div class="view-head">
    <a class="btn ghost small back" href="/projects"><Icon name="left" size={12} />{PROJECTS_TITLE}</a>
    <h1 class="view-title">{label}</h1>
    {#if p?.capture_state}
      <span class={`cap c-${p.capture_state}`} title={CAPTURE_LABEL[p.capture_state].title}>{CAPTURE_LABEL[p.capture_state].label}</span>
    {/if}
    {#if p?.hidden}<span class="hid" title={tr('일지·보드·타임테이블·간트·검색에 나오지 않습니다')}>{tr('숨김')}</span>{/if}
    <span class="spacer"></span>
    {#if name !== ''}
      <a class="btn small" href={boardHref(name)}><Icon name="board" size={13} />{tr('보드에서 보기')}</a>
      {#if p}
        <button class="btn ghost small" disabled={hideBusy} onclick={() => void setHidden(!p.hidden)} title={p.hidden ? tr('다른 화면에 다시 나오게 합니다') : tr('일지·보드·타임테이블·간트·검색에서 빼 둡니다. 기록은 남습니다.')}>
          <Icon name={p.hidden ? 'show' : 'hide'} size={13} />{p.hidden ? tr('다시 보이기') : tr('숨기기')}
        </button>
      {/if}
      {#if !renameUnsupported && p}
        <button class="btn ghost small" onclick={openRename} title={tr('이름을 바꾸거나 다른 프로젝트에 합칩니다')}><Icon name="edit" size={13} />{tr('이름 바꾸기')}</button>
      {/if}
    {/if}
  </div>

  <div class="view-body">
    {#if error && error instanceof ApiError && error.status === 404}
      <StateBox kind="empty" title={tr('프로젝트를 찾을 수 없습니다')}>
        <span>{tr('‘{name}’ 이름으로 된 항목이 없습니다. 이름이 바뀌었거나 합쳐졌을 수 있습니다.', { name: label })}</span>
        <a class="btn small" href="/projects">{tr('프로젝트 목록으로')}</a>
      </StateBox>
    {:else if error && !data}
      <StateBox kind="error" title={tr('프로젝트를 불러오지 못했습니다')} {error} onretry={() => (reloadTick += 1)} />
    {:else if !data || !p}
      <StateBox kind="loading" title={tr('프로젝트 불러오는 중…')} />
    {:else}
      <div class="page">
        <header class="facts">
          {#if p.root}<span class="mono root" title={p.root}>{shortPath(p.root, 5)}</span>{/if}
          {#if p.first_at}<span>{periodText(p.first_at, p.last_at, zone, -1)}</span>{/if}
          <span>{sessionsParts[0]}<strong>{p.sessions}</strong>{sessionsParts[1] ?? ''}</span>
          <span>{entriesParts[0]}<strong>{p.entries}</strong>{entriesParts[1] ?? ''}</span>
          <span>{activeParts[0]}<strong>{fmtMinutes(p.active_minutes)}</strong>{activeParts[1] ?? ''}</span>
        </header>

        <section class="note" aria-labelledby="note-label">
          <div class="sec-head">
            <h2 id="note-label">{noteSaving ? tr('프로젝트 메모 · 저장 중…') : tr('프로젝트 메모')}</h2>
            <span class="spacer"></span>
            {#if data.note}<a class="faint small" href={`/pages/${encodeURIComponent(data.note.id)}`}>{tr('문서로 열기')}</a>{/if}
          </div>
          <div class="note-box">
            {#if noteEditing}
              <EditorPane
                bare
                autofocus={noteEditing}
                value={noteDraft}
                onchange={(v) => (noteDraft = v)}
                onblur={saveNote}
                onsave={saveNote}
                ariaLabel={tr('프로젝트 메모')}
                placeholder={NOTE_PLACEHOLDER}
              />
            {:else}
              <!-- Plain text until it is touched, so reading a project does not load the editor. -->
              <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_static_element_interactions -->
              <div
                class="note-read"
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
        </section>

        <div class="cols">
          <section class="main" aria-labelledby="sessions-label">
            <div class="sec-head">
              <h2 id="sessions-label">{isKorean ? '세션' : 'Sessions'} <span class="faint">{data.sessions.length}</span></h2>
              <span class="spacer"></span>
              {#if data.sessions.length > 1}
                {@const allOpen = data.sessions.every((s) => openSessions[s.session_id])}
                <button
                  class="btn ghost small"
                  onclick={() => {
                    for (const s of data!.sessions) openSessions[s.session_id] = !allOpen;
                  }}
                >
                  <Icon name={allOpen ? 'down' : 'right'} size={11} />{allOpen ? tr('모두 접기') : tr('모두 펼치기')}
                </button>
              {/if}
            </div>

            {#if data.sessions.length === 0}
              <p class="none faint">{tr('이 프로젝트에서 기록된 세션이 없습니다.')}</p>
            {:else}
              <ol class="timeline">
                {#each data.sessions as s (s.session_id)}
                  {@const open = !!openSessions[s.session_id]}
                  <li class="session" class:open>
                    <span class="dot" aria-hidden="true"></span>
                    <article>
                      <h3>
                        <button class="shead" aria-expanded={open} onclick={() => (openSessions[s.session_id] = !open)}>
                          <span class="row1">
                            <span class="twisty" aria-hidden="true"><Icon name={open ? 'down' : 'right'} size={11} /></span>
                            {#if codeOf(s.entries[0])}<span class="code">{codeOf(s.entries[0])}</span>{/if}
                            <span class="stitle">{sessionTitle(s)}</span>
                            <span class="marks">
                              {#if s.has_narrative}
                                <span class="badge edited" title={tr('세션에서 정리한 글이 있습니다')}>{tr('정리 글')}</span>
                              {:else}
                                <span class="badge" title={tr('정리한 글 없이 기록된 사실만 있습니다')}>{tr('서술 없음')}</span>
                              {/if}
                              {#if s.origin !== 'live'}
                                <span class="badge" title={tr('지난 세션 기록 파일에서 가져왔습니다')}>{s.origin === 'import' ? tr('가져옴') : tr('일부 가져옴')}</span>
                              {/if}
                            </span>
                          </span>
                          <span class="row2 mono">
                            {sessionPeriod(s, zone, nowYear)}{#if s.branch}<span class="branch">{' · '}{s.branch}</span>{/if}
                          </span>
                          {#if s.summary && s.summary.trim() !== sessionTitle(s).trim()}
                            <span class="summary">{#if !s.has_narrative}<span class="faint">{tr('첫 요청')}{' · '}</span>{/if}{s.summary}</span>
                          {/if}
                        </button>
                      </h3>
                      {#if factChips(s.counts).length > 0}
                        <p class="chips">
                          {#each factChips(s.counts) as c (c.text)}<span class={`badge ${c.cls}`}>{c.text}</span>{/each}
                        </p>
                      {/if}
                      {#if open}
                        <ul class="days">
                          {#each s.entries as e, i (e.id)}
                            <li>
                              <a class="day mono" href={itemHref(e)} title={tr('이 날의 일지에서 칸 열기')}>
                                {e.local_date ? fmtDateShort(e.local_date) : tr('날짜 없음')}
                              </a>
                              <span class="time mono faint">{fmtTimeRange(e.start_at, e.end_at, zone)}</span>
                              <a class="dtitle" href={itemHref(e)}><TitleText text={dayTitle(e.title, s.entries.length > 1 ? sessionTitle(s) : null, i)} /></a>
                              {#if e.status === 'trivial'}<span class="badge">{tr('사소함')}</span>{/if}
                              <WorkStateControl value={e.work_state} onchange={(st) => setState(e, st)} />
                            </li>
                          {/each}
                        </ul>
                      {/if}
                    </article>
                  </li>
                {/each}
              </ol>
            {/if}
          </section>

          <aside class="side">
            <section aria-labelledby="board-label">
              <div class="sec-head"><h2 id="board-label">{tr('보드')}</h2></div>
              {#if boardTotal === 0}
                <p class="none faint">{tr('진행 상태를 붙인 것이 없습니다. 세션을 펼쳐 날마다 상태를 고를 수 있습니다.')}</p>
              {:else}
                <a class="bcounts" href={boardHref(name)} title={tr('이 프로젝트의 보드 보기')}>
                  {#each WORK_STATES as st (st)}
                    <span class="bc" class:zero={p.work_states[st] === 0}>
                      <span class={`wstate s-${st}`}>{WORK_STATE_LABEL[st]}</span>
                      <strong>{p.work_states[st]}</strong>
                    </span>
                  {/each}
                </a>
              {/if}
            </section>

            <section aria-labelledby="items-label">
              <div class="sec-head"><h2 id="items-label">{tr('할 일 · 문서')} <span class="faint">{others.length}</span></h2></div>
              {#if others.length === 0}
                <p class="none faint">{tr('이 프로젝트로 묶인 할 일이나 문서가 없습니다.')}</p>
              {:else}
                <ul class="items">
                  {#each others as it (it.id)}
                    <li>
                      <span class={`badge kind k-${it.kind}`}>{BOARD_KIND_LABEL[it.kind]}</span>
                      <a href={itemHref(it)}><TitleText text={it.title || tr('(제목 없는 {kind})', { kind: KIND_LABEL[it.kind].toLowerCase() })} /></a>
                      <WorkStateControl value={it.work_state} allowNone={it.kind !== 'task'} onchange={(st) => setState(it, st)} />
                    </li>
                  {/each}
                </ul>
              {/if}
              {#if handEntries.length > 0}
                <h3 class="sub">{tr('직접 쓴 일지')} <span class="faint">{handEntries.length}</span></h3>
                <ul class="items">
                  {#each handEntries as it (it.id)}
                    <li>
                      <span class="badge kind k-entry">{BOARD_KIND_LABEL.entry}</span>
                      <a href={itemHref(it)}><TitleText text={it.title || tr('(제목 없음)')} /></a>
                      <WorkStateControl value={it.work_state} onchange={(st) => setState(it, st)} />
                    </li>
                  {/each}
                </ul>
              {/if}
            </section>

            <section aria-labelledby="files-label">
              <div class="sec-head"><h2 id="files-label">{tr('자주 고친 파일')}</h2></div>
              {#if data.top_files.length === 0}
                <p class="none faint">{tr('기록된 파일 수정이 없습니다.')}</p>
              {:else}
                <ul class="files">
                  {#each files as f (f.path)}
                    <li title={tr('{path} · 수정 {edits}회 · 세션 {sessions}개', { path: f.path, edits: f.edits, sessions: f.sessions })}>
                      <span class="path mono"><bdi>{f.path}</bdi></span>
                      <span class="edits">{tr('{n}회', { n: f.edits })}{#if f.sessions > 1}<span class="faint">{' · '}{tr('세션 {n}', { n: f.sessions })}</span>{/if}</span>
                      <span class="bar" style={`width:${Math.max(4, Math.round((f.edits / maxEdits) * 100))}%`}></span>
                    </li>
                  {/each}
                </ul>
                {#if data.top_files.length > FILES_SHOWN}
                  <button class="btn ghost small" onclick={() => (allFiles = !allFiles)}>
                    {allFiles ? tr('접기') : tr('{n}개 더 보기', { n: data.top_files.length - FILES_SHOWN })}
                  </button>
                {/if}
              {/if}
            </section>
          </aside>
        </div>
      </div>
    {/if}
  </div>
</div>

{#if renaming}
  <dialog class="dialog rename" bind:this={renameDialog} onclose={() => (renaming = false)}>
    <div class="dialog-head">
      <h2>{tr('프로젝트 이름 바꾸기')}</h2>
      <span class="spacer"></span>
      <button class="btn ghost icon" onclick={() => renameDialog?.close()} aria-label={tr('닫기')}><Icon name="close" /></button>
    </div>
    <form
      class="rename-form"
      onsubmit={(e) => {
        e.preventDefault();
        void submitRename();
      }}
    >
      <label class="field">
        <span class="label">{tr('새 이름')}</span>
        <input class="input" bind:value={renameTo} list="rename-projects" autocomplete="off" />
        <datalist id="rename-projects">
          {#each lookups.projects.filter((x) => x.name !== name) as x (x.name)}<option value={x.name}></option>{/each}
        </datalist>
      </label>
      <p class="hint">
        {tr('이 프로젝트의 일지, 할 일, 문서가 모두 새 이름으로 옮겨집니다. 예전 폴더 이름으로 들어오는 다음 세션도 새 이름 아래에 기록됩니다.')}
      </p>
      {#if mergeInto}
        <p class="warn" role="alert">
          {tr('‘{target}’ 은 이미 있는 프로젝트입니다. 두 프로젝트가 하나로 합쳐지며,', { target })} <strong>{tr('합친 뒤에는 되돌릴 수 없습니다.')}</strong>
        </p>
      {/if}
      <div class="row">
        <span class="spacer"></span>
        <button type="button" class="btn" onclick={() => renameDialog?.close()}>{isKorean ? '취소' : 'Cancel'}</button>
        <button type="submit" class={`btn ${mergeInto ? 'danger' : 'primary'}`} disabled={!target || target === name || renameBusy}>
          {mergeInto ? tr('‘{target}’ 에 합치기', { target }) : tr('이름 바꾸기')}
        </button>
      </div>
    </form>
  </dialog>
{/if}

<style>
  .back {
    margin-left: -6px;
  }
  .small {
    font-size: 12.5px;
  }
  .hid {
    padding: 1px 7px;
    border: 1px solid var(--border-strong);
    border-radius: 999px;
    font-size: 11.5px;
    color: var(--text-3);
    white-space: nowrap;
  }
  .cap {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 12px;
    color: var(--text-3);
    white-space: nowrap;
  }
  .cap::before {
    content: "";
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--border-strong);
  }
  .cap.c-on {
    color: var(--ok);
  }
  .cap.c-on::before {
    background: var(--ok);
  }
  .cap.c-pending {
    color: var(--warn);
  }
  .cap.c-pending::before {
    background: var(--warn);
  }
  .page {
    max-width: 1180px;
    margin: 0 auto;
    padding: 14px 20px 60px;
  }
  .view-body :global(.state) {
    margin-left: 20px;
  }
  .facts {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 16px;
    margin-bottom: 12px;
    font-size: 13px;
    color: var(--text-2);
  }
  .facts strong {
    color: var(--text);
  }
  .root {
    color: var(--text-3);
  }
  .sec-head {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 26px;
    margin-bottom: 4px;
  }
  h2 {
    font-size: 12.5px;
    font-weight: 700;
    color: var(--text-2);
  }
  .note {
    margin-bottom: 18px;
  }
  .note-box {
    min-height: 40px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface);
  }
  .note-box:focus-within {
    border-color: var(--accent);
  }
  .note-read {
    min-height: 38px;
    padding: 8px 12px;
    cursor: text;
  }
  .note-read,
  .note-read :global(.md) {
    font-size: 14px;
    line-height: 1.6;
  }
  .cols {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 320px;
    gap: 28px;
    align-items: start;
  }
  .none {
    margin: 0;
    padding: 6px 0;
    font-size: 13px;
  }

  /* ---- sessions as a timeline ---- */
  .timeline {
    display: grid;
    gap: 8px;
    margin: 0;
    padding: 0 0 0 18px;
    list-style: none;
    border-left: 2px solid var(--border);
    margin-left: 5px;
  }
  .session {
    position: relative;
  }
  .dot {
    position: absolute;
    left: -25px;
    top: 15px;
    width: 12px;
    height: 12px;
    border: 2px solid var(--border-strong);
    border-radius: 50%;
    background: var(--bg);
  }
  .session.open .dot {
    border-color: var(--accent);
    background: var(--accent);
  }
  article {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  h3 {
    font-size: inherit;
    font-weight: inherit;
  }
  .shead {
    display: grid;
    gap: 2px;
    width: 100%;
    padding: 9px 12px 6px 8px;
    border: 0;
    border-radius: var(--radius);
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .row1 {
    display: flex;
    align-items: baseline;
    gap: 8px;
  }
  .twisty {
    flex: none;
    align-self: center;
    display: grid;
    place-items: center;
    width: 14px;
    color: var(--text-3);
  }
  .stitle {
    flex: 1;
    min-width: 0;
    font-size: 15px;
    font-weight: 700;
    line-height: 1.4;
    letter-spacing: -0.01em;
  }
  .shead:hover .stitle {
    text-decoration: underline;
    text-decoration-color: var(--border-strong);
    text-underline-offset: 3px;
  }
  .marks {
    flex: none;
    align-self: center;
    display: inline-flex;
    gap: 4px;
  }
  .row2 {
    padding-left: 22px;
    font-size: 12.5px;
    font-weight: 600;
    color: var(--text-2);
    font-variant-numeric: tabular-nums;
  }
  .branch {
    font-weight: 400;
    color: var(--text-3);
  }
  .summary {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
    padding-left: 22px;
    font-size: 13px;
    color: var(--text-2);
  }
  .session.open .summary {
    display: block;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    margin: 0;
    padding: 0 12px 9px 30px;
  }
  .days {
    display: grid;
    margin: 0;
    padding: 4px 10px 8px 30px;
    border-top: 1px solid var(--border);
    list-style: none;
  }
  .days li {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 32px;
    padding: 2px 0;
    border-bottom: 1px dashed var(--border);
    font-size: 13px;
  }
  .days li:last-child {
    border-bottom: 0;
  }
  .day {
    flex: none;
    width: 92px;
    font-size: 12.5px;
    font-weight: 600;
    text-decoration: none;
  }
  .day:hover {
    text-decoration: underline;
  }
  .time {
    flex: none;
    width: 84px;
    font-size: 12px;
  }
  .dtitle {
    flex: 1;
    min-width: 0;
    color: var(--text);
    text-decoration: none;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .dtitle:hover {
    text-decoration: underline;
    text-decoration-color: var(--border-strong);
  }

  /* ---- side ---- */
  .side {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 20px;
    min-width: 0;
  }
  .bcounts {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 6px;
    text-decoration: none;
  }
  .bc {
    display: grid;
    gap: 4px;
    padding: 7px 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface);
  }
  .bc strong {
    font-size: 17px;
    line-height: 1;
    color: var(--text);
    font-variant-numeric: tabular-nums;
  }
  .bc.zero strong {
    color: var(--text-3);
    font-weight: 400;
  }
  .bcounts:hover .bc {
    border-color: var(--border-strong);
  }
  .items,
  .files {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .items li {
    display: flex;
    align-items: center;
    gap: 7px;
    min-height: 32px;
    border-bottom: 1px dashed var(--border);
    font-size: 13px;
  }
  .items li:last-child {
    border-bottom: 0;
  }
  .items a {
    flex: 1;
    min-width: 0;
    color: var(--text);
    text-decoration: none;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .items a:hover {
    text-decoration: underline;
    text-decoration-color: var(--border-strong);
  }
  .kind {
    flex: none;
  }
  .k-entry {
    border-color: transparent;
    background: var(--actual-soft);
    color: var(--actual-soft-text);
  }
  .k-page {
    border-color: transparent;
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .sub {
    margin: 10px 0 2px;
    font-size: 12px;
    font-weight: 700;
    color: var(--text-2);
  }
  .files li {
    position: relative;
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 4px 0 6px;
    font-size: 12.5px;
  }
  .path {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    /* Keep the file name: a long path loses its beginning, not its end. */
    direction: rtl;
    text-align: left;
  }
  .edits {
    flex: none;
    color: var(--text-2);
    font-variant-numeric: tabular-nums;
  }
  .bar {
    position: absolute;
    left: 0;
    bottom: 1px;
    height: 2px;
    border-radius: 1px;
    background: var(--actual);
    opacity: 0.7;
  }

  /* ---- rename ---- */
  dialog.rename {
    width: min(460px, calc(100vw - 32px));
  }
  .rename-form {
    display: grid;
    gap: 10px;
    padding: 14px;
  }
  .hint {
    font-size: 12.5px;
    color: var(--text-2);
  }
  .warn {
    padding: 8px 10px;
    border: 1px solid var(--fail);
    border-radius: var(--radius-sm);
    background: var(--fail-soft);
    font-size: 12.5px;
  }

  @media (max-width: 1240px) {
    .cols {
      grid-template-columns: minmax(0, 1fr);
      gap: 22px;
    }
    .side {
      grid-template-columns: repeat(2, minmax(0, 1fr));
      align-items: start;
      gap: 20px 28px;
    }
    .side > section:first-child {
      grid-column: 1 / -1;
      max-width: 420px;
    }
    .page {
      padding-left: 14px;
      padding-right: 14px;
    }
  }
  @media (max-width: 720px) {
    .side {
      grid-template-columns: minmax(0, 1fr);
    }
    .time {
      display: none;
    }
    .days {
      padding-left: 12px;
    }
  }
</style>
