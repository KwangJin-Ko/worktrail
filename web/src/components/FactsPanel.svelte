<script lang="ts">
  // The machine-owned "facts" layer of a session entry: what was touched and run.
  import type { Facts } from '../lib/types';
  import { fmtMinutes, fmtTime, fmtTimeRange } from '../lib/time';
  import { tz } from '../lib/stores.svelte';
  import { tr } from '../lib/i18n';
  import { deliveredLabel, deliveredMeaning } from '../lib/delivered';

  let { facts }: { facts: Facts } = $props();

  const zone = $derived(tz());
  const TEST_LABEL = { passed: tr('통과'), failed: tr('실패'), unknown: tr('알 수 없음') } as const;
  const TEST_CLASS = { passed: 'ok', failed: 'fail', unknown: 'unknown' } as const;
</script>

<div class="facts">
  <dl class="meta">
    <div><dt>{tr('활동')}</dt><dd>{fmtMinutes(facts.active_minutes)}</dd></div>
    {#if facts.active_spans.length > 0}
      <div>
        <dt>{tr('구간')}</dt>
        <dd class="mono">{facts.active_spans.map(([a, b]) => fmtTimeRange(a, b, zone)).join('  ·  ')}</dd>
      </div>
    {/if}
    {#if facts.git.root_name || facts.git.branch}
      <div><dt>{tr('저장소')}</dt><dd class="mono">{facts.git.root_name ?? '?'}{facts.git.branch ? ` @ ${facts.git.branch}` : ''}</dd></div>
    {/if}
    <div><dt>{tr('세션')}</dt><dd class="mono">{facts.session_id}</dd></div>
    {#if facts.end_reason}<div><dt>{tr('종료')}</dt><dd>{facts.end_reason}</dd></div>{/if}
  </dl>

  {#if facts.files.length > 0}
    <section>
      <h4>{tr('수정 파일')} <span class="n">{facts.files.length}</span></h4>
      <ul>
        {#each facts.files as f (f.path)}
          <li class="line">
            <span class="mono grow">{f.path}</span>
            <span class="faint">{tr('{n}회', { n: f.edits })}</span>
            {#if f.via === 'git'}<span class="badge" title={tr('도구 호출이 아니라 git 상태에서 확인된 변경')}>git</span>{/if}
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if facts.tests.length > 0}
    <section>
      <h4>{tr('테스트')} <span class="n">{facts.tests.length}</span></h4>
      <ul>
        {#each facts.tests as tst, i (i)}
          <li class="line">
            <span class="time mono">{fmtTime(tst.ts, zone)}</span>
            <span class={`badge ${TEST_CLASS[tst.status]}`}>{TEST_LABEL[tst.status]}</span>
            <span class="mono grow">{tst.cmd}</span>
            {#if tst.summary}<span class="muted">{tst.summary}</span>{/if}
          </li>
        {/each}
      </ul>
      <p class="note">{tr('테스트 결과는 도구가 출력한 내용이며 독립된 검증이 아닙니다.')}</p>
    </section>
  {/if}

  {#if facts.commands.length > 0}
    <section>
      <h4>{tr('실행 명령')} <span class="n">{facts.commands.length}</span></h4>
      <ul>
        {#each facts.commands as c, i (i)}
          <li class="line">
            <span class="time mono">{fmtTime(c.ts, zone)}</span>
            <span class={`badge ${c.status === 'failed' ? 'fail' : 'unknown'}`}>{c.status === 'failed' ? tr('실패') : tr('실행')}</span>
            <span class="mono grow">{c.cmd}</span>
            {#if c.desc}<span class="muted">{c.desc}</span>{/if}
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if facts.git.commits.length > 0}
    <section>
      <h4>{tr('커밋')} <span class="n">{facts.git.commits.length}</span></h4>
      <ul>
        {#each facts.git.commits as c (c.sha)}
          <li class="line"><span class="mono sha">{c.sha.slice(0, 7)}</span><span class="grow">{c.subject}</span></li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if facts.prompts.length > 0}
    <section>
      <h4>{tr('프롬프트')} <span class="n">{facts.prompts.length}</span></h4>
      <ul>
        {#each facts.prompts as p, i (i)}
          <li class="line">
            <span class="time mono">{fmtTime(p.ts, zone)}</span>
            {#if p.from}
              <span class="badge from" title={deliveredMeaning(p.from)}>{deliveredLabel(p.from)}</span>
              <span class="grow said">{p.text || tr('(내용이 남아 있지 않습니다)')}</span>
            {:else}
              <span class="grow">{p.text}</span>
            {/if}
          </li>
        {/each}
      </ul>
    </section>
  {/if}
</div>

<style>
  .facts {
    display: grid;
    gap: 12px;
    padding: 10px 14px 12px;
    font-size: 12.5px;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 18px;
    margin: 0;
  }
  .meta div {
    display: flex;
    gap: 6px;
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
  }
  h4 {
    margin: 0 0 3px;
    font-size: 12px;
    font-weight: 700;
    color: var(--text-2);
  }
  .n {
    font-weight: 400;
    color: var(--text-3);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .line {
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 2px 0;
    border-top: 1px solid var(--border);
  }
  .line:first-child {
    border-top: 0;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .time {
    color: var(--text-3);
  }
  .from {
    flex: none;
    max-width: 16em;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .said {
    white-space: pre-line;
    color: var(--text-2);
  }
  .sha {
    color: var(--actual);
  }
  .note {
    margin-top: 4px;
    color: var(--text-3);
    font-size: 11.5px;
  }
</style>
