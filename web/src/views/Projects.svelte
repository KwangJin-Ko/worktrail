<script lang="ts">
  import { APP_NAME } from '../lib/brand';
  import { isKorean, tr } from '../lib/i18n';
  // 프로젝트: the folders the owner works in, most recent first. /projects/:name opens one of them.
  import { api } from '../lib/api';
  import type { JournalDaySummary, ProjectSummary } from '../lib/types';
  import { WORK_STATES, WORK_STATE_LABEL } from '../lib/labels';
  import {
    CAPTURE_LABEL, agoText, boardHref, filterProjects, orderProjects, projectHref, projectLabel, projectOfParam, shortPath, weeklyActivity,
  } from '../lib/projects';
  import { addDays, fmtMinutes, journalDateOf } from '../lib/time';
  import { router } from '../lib/router.svelte';
  import { dayBoundaryHour, loadLookups, toast, toastError, tz } from '../lib/stores.svelte';
  import Icon from '../components/Icon.svelte';
  import StateBox from '../components/StateBox.svelte';
  import ProjectPage from './ProjectPage.svelte';

  const WEEKS = 12;
  // The section name is plural in English; the same Korean word is the singular field label elsewhere.
  const PROJECTS_TITLE = isKorean ? '프로젝트' : 'Projects';
  // The words around the number, which is set in bold.
  const sessionsParts = tr('{n} 세션').split('{n}');
  const param = $derived(router.route.name === 'projects' ? router.route.param : null);

  let projects = $state<ProjectSummary[] | null>(null);
  let days = $state<JournalDaySummary[]>([]);
  let error = $state<unknown>(null);
  let text = $state('');
  let reloadTick = $state(0);

  const zone = $derived(tz());
  const today = $derived(journalDateOf(Date.now(), zone, dayBoundaryHour()));

  $effect(() => {
    // The list is loaded when it is looked at (also again after coming back from a project page).
    if (param !== null) return;
    void reloadTick;
    const ctl = new AbortController();
    error = null;
    api.projects(ctl.signal).then(
      (list) => (projects = list),
      (e) => {
        if (!ctl.signal.aborted) error = e;
      },
    );
    // The activity strip comes from the journal's day summaries; the list works without it.
    api.journalRange(addDays(today, -(WEEKS * 7 - 1)), today, ctl.signal).then(
      (list) => (days = list),
      () => {},
    );
    return () => ctl.abort();
  });

  $effect(() => {
    if (param === null) document.title = `${PROJECTS_TITLE} · ${APP_NAME}`;
  });

  const all = $derived(orderProjects(projects ?? []));
  // Hidden projects are kept apart at the bottom, where they can be shown again.
  const ordered = $derived(all.filter((p) => !p.hidden));
  const hiddenList = $derived(all.filter((p) => p.hidden));
  const shown = $derived(filterProjects(ordered, text));
  let hiddenOpen = $state(false);

  // ---- rename / merge (the same thing the project page offers) ----
  let renameOf = $state<ProjectSummary | null>(null);
  let renameTo = $state('');
  let renameBusy = $state(false);
  let renameDialog = $state<HTMLDialogElement>();
  const target = $derived(renameTo.normalize('NFC').trim());
  const mergeInto = $derived(renameOf !== null && target !== '' && target !== renameOf.name && all.some((x) => x.name === target));
  function openRename(p: ProjectSummary): void {
    renameTo = p.name;
    renameOf = p;
  }
  $effect(() => {
    if (renameOf && renameDialog && !renameDialog.open) renameDialog.showModal();
  });
  async function submitRename(): Promise<void> {
    const from = renameOf?.name;
    if (!from || !target || target === from || renameBusy) return;
    renameBusy = true;
    const merged = mergeInto;
    try {
      await api.renameProject(from, target);
      renameDialog?.close();
      toast(merged ? tr('‘{from}’ 을 ‘{target}’ 에 합쳤습니다.', { from, target }) : tr('프로젝트 이름을 ‘{target}’ 로 바꿨습니다.', { target }));
      void loadLookups(true);
      reloadTick += 1;
    } catch (e) {
      toastError(e, tr('이름을 바꾸지 못했습니다.'));
    } finally {
      renameBusy = false;
    }
  }

  async function setHidden(p: ProjectSummary, hidden: boolean): Promise<void> {
    try {
      await api.setProjectHidden(p.name, hidden);
      projects = (projects ?? []).map((x) => (x.name === p.name ? { ...x, hidden } : x));
      if (hidden) {
        toast(tr('‘{name}’ 을(를) 숨겼습니다. 기록은 그대로 남습니다.', { name: p.name }), 'info', 4000, { label: tr('되돌리기'), run: () => void setHidden(p, false) });
      } else {
        toast(tr('‘{name}’ 을(를) 다시 보이게 했습니다.', { name: p.name }));
        // The activity strip leaves hidden projects out: load it again.
        reloadTick += 1;
      }
    } catch (e) {
      toastError(e, tr('바꾸지 못했습니다.'));
    }
  }
  const activity = $derived(weeklyActivity(days, today, WEEKS));
  const dateOf = (iso: string) => journalDateOf(iso, zone, dayBoundaryHour());
  const boardTotal = (p: ProjectSummary) => WORK_STATES.reduce((s, st) => s + (p.work_states?.[st] ?? 0), 0);
</script>

{#if param !== null}
  {#key param}
    <ProjectPage name={projectOfParam(param)} />
  {/key}
{:else}
  <div class="view">
    <div class="view-head">
      <h1 class="view-title">{PROJECTS_TITLE}</h1>
      <label class="find">
        <Icon name="search" size={13} />
        <input bind:value={text} placeholder={tr('프로젝트 찾기 (이름, 폴더)')} aria-label={tr('프로젝트 찾기')} autocomplete="off" spellcheck="false" />
        {#if text}
          <button class="btn ghost icon small" onclick={() => (text = '')} aria-label={tr('찾는 글자 지우기')}><Icon name="close" size={12} /></button>
        {/if}
      </label>
      <span class="spacer"></span>
      {#if projects}<span class="muted small">{shown.length === ordered.length ? tr('{n}개 · 최근 작업 순', { n: ordered.length }) : tr('{n}개 중 {m}개 · 최근 작업 순', { n: ordered.length, m: shown.length })}</span>{/if}
    </div>

    <div class="view-body">
      <div class="column">
        {#if error}
          <StateBox kind="error" title={tr('프로젝트를 불러오지 못했습니다')} {error} onretry={() => (reloadTick += 1)} />
        {:else if !projects}
          <StateBox kind="loading" title={tr('프로젝트 불러오는 중…')} />
        {:else if all.length === 0}
          <StateBox kind="empty" title={tr('아직 프로젝트가 없습니다')}>
            <span>{tr('Claude 세션을 연 폴더 이름이 프로젝트가 됩니다. 기록이 쌓이면 폴더별로 여기에 모입니다. 할 일이나 문서의 속성에서 프로젝트 이름을 적어도 생깁니다.')}</span>
          </StateBox>
        {:else if ordered.length === 0}
          <StateBox kind="empty" title={tr('보이는 프로젝트가 없습니다')}>
            <span>{tr('모든 프로젝트를 숨겼습니다. 아래에서 다시 보이게 할 수 있습니다.')}</span>
          </StateBox>
        {:else if shown.length === 0}
          <StateBox kind="empty" title={tr('맞는 프로젝트가 없습니다')}>
            <button class="btn small" onclick={() => (text = '')}>{tr('찾는 글자 지우기')}</button>
          </StateBox>
        {:else}
          <ul class="plist">
            {#each shown as p (p.name)}
              {@const strip = activity.get(p.name)}
              {@const cap = p.capture_state ? CAPTURE_LABEL[p.capture_state] : null}
              <li class="prow" class:idle={p.count === 0} class:none={p.name === ''}>
                <div class="main">
                  <div class="line">
                    <a class="name" href={projectHref(p.name)}>{projectLabel(p.name)}</a>
                    {#if cap}<span class={`cap c-${p.capture_state}`} title={cap.title}>{cap.label}</span>{/if}
                  </div>
                  {#if p.root}<div class="root mono" title={p.root}>{shortPath(p.root)}</div>{/if}
                  {#if p.last_title}
                    <div class="last" title={tr('가장 최근 작업')}>{p.last_title}</div>
                  {:else if p.count === 0}
                    <div class="last faint">{tr('아직 기록된 작업이 없습니다')}</div>
                  {/if}
                </div>

                <div class="strip" role="img" aria-label={tr('최근 {weeks}주 활동: {days}일', { weeks: WEEKS, days: strip ? strip.reduce((s, n) => s + n, 0) : 0 })} title={tr('최근 {weeks}주, 주마다 작업한 날 수', { weeks: WEEKS })}>
                  {#each strip ?? Array.from({ length: WEEKS }, () => 0) as n, i (i)}
                    <span class="wk" class:on={n > 0} style={`height:${n > 0 ? 5 + Math.min(7, n) * 3 : 3}px`}></span>
                  {/each}
                </div>

                <div class="nums">
                  {#if p.sessions > 0 || p.entries > 0}
                    <span>{sessionsParts[0]}<strong>{p.sessions}</strong>{sessionsParts[1] ?? ''}</span>
                    <span class="muted">{tr('활동 {time}', { time: fmtMinutes(p.active_minutes) })}</span>
                  {:else if p.count > 0}
                    <span class="muted">{tr('항목 {n}개', { n: p.count })}</span>
                  {/if}
                </div>

                <div class="when">
                  {#if p.last_at}
                    <span>{agoText(dateOf(p.last_at), today)}</span>
                    <span class="faint mono">{dateOf(p.last_at).slice(5).replace('-', '/')}</span>
                  {/if}
                </div>

                <div class="states">
                  {#if boardTotal(p) > 0}
                    <a href={boardHref(p.name)} title={tr('이 프로젝트의 보드 보기')}>
                      {#each WORK_STATES.filter((st) => p.work_states[st] > 0) as st (st)}
                        <span class={`wstate s-${st}`}>{WORK_STATE_LABEL[st]} {p.work_states[st]}</span>
                      {/each}
                    </a>
                  {/if}
                </div>

                <div class="act">
                  {#if p.name !== ''}
                    <button class="btn ghost icon small" onclick={() => openRename(p)} title={tr('이름 바꾸기 (있는 이름을 적으면 합쳐집니다)')} aria-label={tr('{name} 이름 바꾸기', { name: p.name })}>
                      <Icon name="edit" size={14} />
                    </button>
                    <button class="btn ghost icon small" onclick={() => void setHidden(p, true)} title={tr('숨기기: 일지·보드·타임테이블·간트·검색에서 빼 둡니다')} aria-label={tr('{name} 숨기기', { name: p.name })}>
                      <Icon name="hide" size={14} />
                    </button>
                  {/if}
                </div>
              </li>
            {/each}
          </ul>
        {/if}

        {#if projects && hiddenList.length > 0}
          <section class="hidden-box">
            <button class="hidden-toggle" onclick={() => (hiddenOpen = !hiddenOpen)} aria-expanded={hiddenOpen}>
              <Icon name={hiddenOpen ? 'down' : 'right'} size={12} />{tr('숨긴 프로젝트 {n}개', { n: hiddenList.length })}
            </button>
            {#if hiddenOpen}
              <p class="hidden-note">{tr('숨긴 프로젝트는 일지, 보드, 타임테이블, 간트, 검색에 나오지 않습니다. 기록은 계속 쌓이고, 이름을 누르면 그 프로젝트 화면은 열립니다.')}</p>
              <ul class="hlist">
                {#each hiddenList as p (p.name)}
                  <li>
                    <a href={projectHref(p.name)}>{projectLabel(p.name)}</a>
                    <span class="muted small">
                      {#if p.sessions > 0}{tr('{n} 세션', { n: p.sessions })}{:else if p.count > 0}{tr('항목 {n}개', { n: p.count })}{/if}{#if p.last_at} · {agoText(dateOf(p.last_at), today)}{/if}
                    </span>
                    <span class="spacer"></span>
                    <button class="btn small" onclick={() => void setHidden(p, false)}><Icon name="show" size={13} />{tr('다시 보이기')}</button>
                  </li>
                {/each}
              </ul>
            {/if}
          </section>
        {/if}
      </div>
    </div>
  </div>

  {#if renameOf}
    <dialog class="dialog rename" bind:this={renameDialog} onclose={() => (renameOf = null)}>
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
          <input class="input" bind:value={renameTo} list="list-rename-projects" autocomplete="off" />
          <datalist id="list-rename-projects">
            {#each all.filter((x) => x.name !== '' && x.name !== renameOf?.name) as x (x.name)}<option value={x.name}></option>{/each}
          </datalist>
        </label>
        <p class="hint">{tr('이 프로젝트의 일지, 할 일, 문서가 모두 새 이름으로 옮겨집니다. 예전 폴더 이름으로 들어오는 다음 세션도 새 이름 아래에 기록됩니다.')}</p>
        {#if mergeInto}
          <p class="warn" role="alert">{tr('‘{target}’ 은 이미 있는 프로젝트입니다. 두 프로젝트가 하나로 합쳐지며,', { target })} <strong>{tr('합친 뒤에는 되돌릴 수 없습니다.')}</strong></p>
        {/if}
        <div class="row">
          <span class="spacer"></span>
          <button type="button" class="btn" onclick={() => renameDialog?.close()}>{isKorean ? '취소' : 'Cancel'}</button>
          <button type="submit" class={`btn ${mergeInto ? 'danger' : 'primary'}`} disabled={!target || target === renameOf.name || renameBusy}>
            {mergeInto ? tr('‘{target}’ 에 합치기', { target }) : tr('이름 바꾸기')}
          </button>
        </div>
      </form>
    </dialog>
  {/if}
{/if}

<style>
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
  .find {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 260px;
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
  .small {
    font-size: 12.5px;
  }
  .column {
    max-width: 1080px;
    margin: 0 auto;
    padding: 14px 20px 60px;
  }
  .column :global(.state) {
    margin-left: 0;
  }
  .plist {
    display: grid;
    gap: 6px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .prow {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 106px 118px 76px 58px;
    grid-template-areas:
      "main strip nums when act"
      "main states states states act";
    align-items: center;
    gap: 4px 18px;
    padding: 10px 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .prow:hover {
    border-color: var(--border-strong);
  }
  .prow.idle,
  .prow.none {
    background: transparent;
    border-style: dashed;
  }
  .prow.idle .name {
    color: var(--text-2);
    font-weight: 600;
  }
  .main {
    grid-area: main;
    min-width: 0;
    display: grid;
    gap: 1px;
  }
  .line {
    display: flex;
    align-items: baseline;
    gap: 10px;
    min-width: 0;
  }
  .name {
    min-width: 0;
    color: var(--text);
    font-size: 15px;
    font-weight: 700;
    letter-spacing: -0.01em;
    text-decoration: none;
  }
  .name:hover {
    text-decoration: underline;
    text-decoration-color: var(--border-strong);
    text-underline-offset: 3px;
  }
  /* The whole row is the target of the name link. */
  .prow {
    position: relative;
  }
  .name::after {
    content: "";
    position: absolute;
    inset: 0;
  }
  .states a {
    position: relative;
    z-index: 1;
  }
  .act {
    grid-area: act;
    position: relative;
    z-index: 1;
    display: flex;
    justify-content: flex-end;
    color: var(--text-3);
  }
  .hidden-box {
    margin-top: 22px;
    border-top: 1px solid var(--border);
    padding-top: 10px;
  }
  .hidden-toggle {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 6px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-2);
    font-size: 13px;
    cursor: pointer;
  }
  .hidden-toggle:hover {
    background: var(--surface-2, var(--surface));
    color: var(--text);
  }
  .hidden-note {
    margin: 6px 6px 8px;
    font-size: 12.5px;
    color: var(--text-3);
  }
  .hlist {
    display: grid;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .hlist li {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 6px;
    border-bottom: 1px solid var(--border);
    min-width: 0;
  }
  .hlist li:last-child {
    border-bottom: 0;
  }
  .hlist a {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-2);
    font-weight: 600;
    text-decoration: none;
  }
  .hlist a:hover {
    text-decoration: underline;
  }
  .hlist .spacer {
    flex: 1;
  }
  .hlist .muted {
    white-space: nowrap;
  }
  .cap {
    flex: none;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 11.5px;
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
  .root {
    font-size: 11.5px;
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .last {
    margin-top: 2px;
    font-size: 13px;
    color: var(--text-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .strip {
    grid-area: strip;
    display: flex;
    align-items: flex-end;
    gap: 3px;
    height: 26px;
  }
  .wk {
    width: 6px;
    border-radius: 1.5px;
    background: var(--surface-3);
  }
  .wk.on {
    background: var(--actual);
  }
  .nums {
    grid-area: nums;
    display: grid;
    font-size: 12.5px;
    line-height: 1.45;
    white-space: nowrap;
  }
  .when {
    grid-area: when;
    display: grid;
    justify-items: end;
    font-size: 12.5px;
    line-height: 1.45;
    white-space: nowrap;
  }
  .states {
    grid-area: states;
    min-height: 0;
  }
  .states a {
    display: inline-flex;
    flex-wrap: wrap;
    gap: 4px 12px;
    text-decoration: none;
  }
  .states a:hover .wstate {
    text-decoration: underline;
  }
  @media (max-width: 1100px) {
    .prow {
      grid-template-columns: minmax(0, 1fr) 106px 104px 58px;
      grid-template-areas:
        "main strip nums act"
        "main states when act";
      gap: 4px 14px;
    }
    .when {
      display: flex;
      gap: 6px;
      justify-content: flex-end;
    }
    .column {
      padding-left: 14px;
      padding-right: 14px;
    }
  }
  @media (max-width: 700px) {
    .prow {
      grid-template-columns: minmax(0, 1fr) auto 58px;
      grid-template-areas:
        "main when act"
        "nums strip strip"
        "states states states";
    }
    .nums {
      display: flex;
      gap: 8px;
    }
  }
</style>
