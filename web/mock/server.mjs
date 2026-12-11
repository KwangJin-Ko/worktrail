// In-memory mock of docs/api-v1.md for UI development and screenshots.
// Enabled with KJKO_MOCK=1 (see vite.config.ts). Nothing here ships in the build.
// All sample content carries the tag "샘플". State resets when the dev server restarts.
// Shapes follow the real server (crates/server): millisecond timestamps, ItemLite lists, result.date,
// subtree delete/restore, one day note per date. Keep it that way when the contract changes.

const TZ_OFFSET_MIN = 9 * 60; // the mock owner lives in Asia/Seoul (no DST)
const DAY_BOUNDARY_HOUR = 4;

const pad = (n, l = 2) => String(n).padStart(l, '0');

function journalDateOf(ms) {
  const d = new Date(ms + TZ_OFFSET_MIN * 60000 - DAY_BOUNDARY_HOUR * 3600000);
  return `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())}`;
}
function addDays(dateStr, n) {
  const [y, m, d] = dateStr.split('-').map(Number);
  const t = new Date(Date.UTC(y, m - 1, d + n));
  return `${t.getUTCFullYear()}-${pad(t.getUTCMonth() + 1)}-${pad(t.getUTCDate())}`;
}
/** Wall time in the owner zone -> RFC 3339 UTC. Hours >= 24 roll into the next day. */
function at(dateStr, hm) {
  const [y, m, d] = dateStr.split('-').map(Number);
  const [h, mi] = hm.split(':').map(Number);
  const ms = Date.UTC(y, m - 1, d, h, mi) - TZ_OFFSET_MIN * 60000;
  // Millisecond precision, like the real server (and JavaScript's toISOString()).
  return new Date(ms).toISOString();
}

const WORK_STATES = ['todo', 'doing', 'done', 'cancelled'];

let idSeq = 0;
function newId() {
  idSeq += 1;
  return '01KJKWM0CK' + idSeq.toString(32).toUpperCase().padStart(16, '0');
}

let clock = Date.now() - 60000;
function stamp() {
  clock += 1000;
  return new Date(clock).toISOString();
}

function buildState(today, SMALL = false) {
  /** @type {Map<string, any>} */
  const items = new Map();
  /** @type {{src: string, dst: string, rel: string}[]} */
  const links = [];
  /** @type {Map<string, any[]>} */
  const revisions = new Map();
  let revSeq = 0;

  function add(partial) {
    const now = stamp();
    const item = {
      id: newId(),
      kind: 'page',
      title: '',
      body_md: '',
      parent_id: null,
      start_at: null,
      end_at: null,
      all_day: false,
      local_date: null,
      status: null,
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
      ...partial,
    };
    // A task's status IS its progress state; other kinds carry one only when the owner sets it.
    if (item.kind === 'task') {
      item.status = WORK_STATES.includes(item.status) ? item.status : WORK_STATES.includes(item.work_state) ? item.work_state : 'todo';
      item.work_state = item.status;
    }
    if (item.work_state && !item.work_state_at) item.work_state_at = now;
    if (item.local_date === null && item.start_at) item.local_date = journalDateOf(Date.parse(item.start_at));
    items.set(item.id, item);
    return item;
  }

  function facts(date, sessionId, spans, extra) {
    const active_spans = spans.map(([a, b]) => [at(date, a), at(date, b)]);
    const active_minutes = active_spans.reduce((s, [a, b]) => s + Math.round((Date.parse(b) - Date.parse(a)) / 60000), 0);
    return {
      session_id: sessionId,
      project: 'workspace',
      git: { root_name: 'workspace', branch: 'main', start_sha: 'a1b2c3d', end_sha: 'e4f5a6b', commits: [] },
      active_spans,
      active_minutes,
      prompts: [],
      files: [],
      commands: [],
      tests: [],
      end_reason: 'other',
      has_narrative: true,
      ...extra,
    };
  }

  const yesterday = addDays(today, -1);
  const tomorrow = addDays(today, 1);

  // ---- pages ----
  const roadmap = add({
    kind: 'page',
    title: 'workspace 로드맵',
    tags: ['샘플', '설계'],
    project: 'workspace',
    sort_key: 1,
    body_md: [
      '# workspace 로드맵',
      '',
      '혼자 쓰는 노트·업무관리 도구. Claude Code 작업이 그날 일지에 자동으로 쌓인다.',
      '',
      '## 단계',
      '',
      '1. **M1 수집 먼저** — `kjko-workspace-hook`, 로컬 보관함, 가리기',
      '2. **M2 서버 + 일지 + 검색** — 매일 쓸 수 있는 첫 단계',
      '3. **M3 자동 서술** — `journal_note`, 합치기',
      '',
      '자세한 검색 규칙은 [[검색 설계]] 문서에, 주간 논의는 [[12월 1주차 회의]]에 있다.',
      '아직 없는 문서: [[백업 정책]]',
      '',
      '## 원칙',
      '',
      '- 데이터베이스에 쓰는 것은 서버뿐이다',
      '- 일지, 타임테이블, 간트는 `item` 테이블 하나에 대한 질의 셋이다',
      '',
      '```sql',
      "SELECT id, title FROM item WHERE kind = 'entry' AND local_date = ?1 ORDER BY start_at;",
      '```',
      '',
      '> 기준: 의미 있는 결과 하나에 한 줄.',
      '',
      '| 대상 | 목표 |',
      '|---|---|',
      '| 훅 실행 | 호출당 20ms 이하 |',
      '| 일지 하루 조회 | 50ms 이하 |',
    ].join('\n'),
  });
  add({
    kind: 'page',
    title: '검색 설계',
    work_state: 'doing',
    parent_id: roadmap.id,
    tags: ['샘플', '검색'],
    project: 'workspace',
    sort_key: 1,
    body_md: [
      '# 검색 설계',
      '',
      'FTS5 `trigram` 색인을 쓰고, 2글자 이하 검색어는 `LIKE`로 보조한다.',
      '',
      '- 3글자 이상: `회의록`, `handle_login` — 부분 문자열로 찾는다',
      '- 2글자: `회의`, `버그` — trigram이 못 찾으므로 `LIKE \'%회의%\'`',
      '',
      '상위 문서: [[workspace 로드맵]]',
    ].join('\n'),
  });
  const meetings = add({ kind: 'page', title: '회의록', tags: ['샘플', '회의'], sort_key: 2, body_md: '# 회의록\n\n주간 회의 기록을 모아 둔다.' });
  add({
    kind: 'page',
    title: '12월 1주차 회의',
    parent_id: meetings.id,
    tags: ['샘플', '회의'],
    sort_key: 1,
    body_md: '# 12월 1주차 회의\n\n- 일지 화면 우선\n- 간트는 M5로\n\n관련: [[workspace 로드맵]]',
  });
  add({ kind: 'page', title: '읽을거리', tags: ['샘플'], sort_key: 3, body_md: '# 읽을거리\n\n- [SQLite FTS5](https://www.sqlite.org/fts5.html)\n- [CodeMirror 6](https://codemirror.net/)' });

  // ---- tasks ----
  const m2 = add({
    kind: 'task', title: 'M2 서버 + 일지 + 검색', project: 'workspace', tags: ['샘플'], status: 'doing', progress: 45, sort_key: 1,
    start_at: at(addDays(today, -6), '09:00'), end_at: at(addDays(today, 9), '18:00'),
  });
  const tSchema = add({
    kind: 'task', title: '스키마와 마이그레이션', parent_id: m2.id, project: 'workspace', tags: ['샘플', '서버'], status: 'done', progress: 100, sort_key: 1,
    start_at: at(addDays(today, -6), '09:00'), end_at: at(addDays(today, -3), '18:00'),
    // Finished long ago: outside the board's default "last 30 days" cut.
    work_state_at: at(addDays(today, -45), '18:00'),
  });
  const tIngest = add({
    kind: 'task', title: '수집 엔드포인트와 접기', parent_id: m2.id, project: 'workspace', tags: ['샘플', '서버', '훅'], status: 'doing', progress: 60, sort_key: 2,
    start_at: at(addDays(today, -3), '09:00'), end_at: at(addDays(today, 2), '18:00'),
  });
  const tJournal = add({
    kind: 'task', title: '일지 화면', parent_id: m2.id, project: 'workspace', tags: ['샘플', '화면'], status: 'doing', progress: 30, sort_key: 3,
    start_at: at(addDays(today, -1), '09:00'), end_at: at(addDays(today, 5), '18:00'),
  });
  const tSearch = add({
    kind: 'task', title: '한국어 검색', parent_id: m2.id, project: 'workspace', tags: ['샘플', '검색'], status: 'todo', progress: 0, sort_key: 4,
    start_at: at(addDays(today, 3), '09:00'), end_at: at(addDays(today, 9), '18:00'),
  });
  const m3 = add({
    kind: 'task', title: 'M3 자동 서술', project: 'workspace', tags: ['샘플', '훅'], status: 'todo', progress: 0, sort_key: 2,
    start_at: at(addDays(today, 10), '09:00'), end_at: at(addDays(today, 17), '18:00'),
  });
  add({ kind: 'task', title: '백업 복구 연습', project: 'workspace', tags: ['샘플'], status: 'todo', progress: 0, sort_key: 3 });
  add({ kind: 'task', title: 'README 정리', project: 'dotfiles', tags: ['샘플'], status: 'todo', progress: 0, sort_key: 4 });

  links.push({ src: tIngest.id, dst: tSchema.id, rel: 'depends_on' });
  links.push({ src: tJournal.id, dst: tIngest.id, rel: 'depends_on' });
  links.push({ src: tSearch.id, dst: tSchema.id, rel: 'depends_on' });
  links.push({ src: m3.id, dst: m2.id, rel: 'depends_on' });

  // ---- blocks (planned time) ----
  add({ kind: 'block', title: '접기 로직 마무리', project: 'workspace', tags: ['샘플'], parent_id: tIngest.id, start_at: at(today, '09:30'), end_at: at(today, '11:30') });
  add({ kind: 'block', title: '점심', tags: ['샘플'], start_at: at(today, '12:00'), end_at: at(today, '13:00') });
  add({ kind: 'block', title: '일지 화면 속성 패널', project: 'workspace', tags: ['샘플', '화면'], parent_id: tJournal.id, start_at: at(today, '14:00'), end_at: at(today, '16:30') });
  add({ kind: 'block', title: '주간 정리', tags: ['샘플', '회의'], start_at: at(today, '17:00'), end_at: at(today, '17:40') });
  add({ kind: 'block', title: '검색 질의 해석', project: 'workspace', tags: ['샘플', '검색'], parent_id: tSearch.id, start_at: at(tomorrow, '10:00'), end_at: at(tomorrow, '12:00') });
  add({ kind: 'block', title: '스키마 리뷰', project: 'workspace', tags: ['샘플'], start_at: at(yesterday, '10:00'), end_at: at(yesterday, '11:00') });

  // ---- journal: today ----
  add({ kind: 'day', local_date: today, title: '', tags: ['샘플'], body_md: '오전에는 접기 로직, 오후에는 화면. 저녁 전에 주간 정리.' });

  const e1 = add({
    kind: 'entry', source: 'claude_code', source_ref: `sess-fold#${today}`, status: 'final', project: 'workspace', tags: ['샘플', '서버', '훅'],
    work_state: 'done',
    title: '세션 이벤트를 일지 칸으로 접는 로직 구현',
    start_at: at(today, '09:12'), end_at: at(today, '11:48'), local_date: today,
    body_md: [
      '## 요약',
      '세션 이벤트 전체를 다시 접어 `(session_id, local_date)`마다 일지 칸 하나를 만드는 로직을 넣었다.',
      '',
      '## 한 일',
      '- `workspace-core`에 `fold_session()` 추가, 5분 이상 쉬면 활동 구간을 나눈다',
      '- `locked_fields`에 든 필드는 건너뛰도록 upsert 수정',
      '- 자정을 넘긴 세션을 날짜별로 나누고 `continues` 링크로 연결',
      '',
      '## 최종 선택과 이유',
      '- **이벤트를 매번 전부 다시 접는다** — 증분 갱신보다 느리지만 양식을 바꿔도 예전 세션을 다시 만들 수 있다',
      '- **하루 경계는 04:00** — 새벽 작업이 전날 일지에 남는다',
      '',
      '## 테스트',
      '`cargo test -p workspace-core` 41개 통과 (도구 출력 기준).',
      '',
      '## 남은 일',
      '- `pending_md` 갱신 조건 테스트 보강',
      '- 접기 벤치마크 추가',
    ].join('\n'),
    facts: facts(today, 'sess-fold', [['09:12', '10:05'], ['10:14', '11:48']], {
      git: { root_name: 'workspace', branch: 'main', start_sha: 'a1b2c3d', end_sha: '9f8e7d6',
             commits: [{ sha: '9f8e7d6', subject: 'core: fold session events into journal entries' }, { sha: '3c2b1a0', subject: 'core: split spans on 5 minute gaps' }] },
      prompts: [
        { ts: at(today, '09:12'), text: '세션 이벤트를 일지 칸으로 접는 함수를 workspace-core에 만들어줘. 5분 이상 쉬면 구간을 나눠야 해.' },
        { ts: at(today, '10:14'), text: 'locked_fields에 있는 필드는 덮어쓰지 않게 해줘' },
        { ts: at(today, '11:20'), text: '자정 넘긴 세션은 날짜별로 칸을 나눠줘' },
      ],
      files: [
        { path: 'crates/core/src/fold.rs', edits: 14, via: 'tool' },
        { path: 'crates/core/src/model.rs', edits: 3, via: 'tool' },
        { path: 'crates/server/src/ingest.rs', edits: 6, via: 'tool' },
        { path: 'crates/core/tests/fold.rs', edits: 5, via: 'git' },
      ],
      commands: [
        { ts: at(today, '09:40'), cmd: 'cargo check -p workspace-core', desc: '타입 확인', status: 'ok' },
        { ts: at(today, '10:31'), cmd: 'cargo test -p workspace-core fold', desc: null, status: 'failed' },
        { ts: at(today, '11:02'), cmd: 'cargo test -p workspace-core', desc: '전체 테스트', status: 'ok' },
        { ts: at(today, '11:40'), cmd: 'git commit -m "core: fold session events into journal entries"', desc: null, status: 'ok' },
      ],
      tests: [
        { ts: at(today, '10:31'), cmd: 'cargo test -p workspace-core fold', status: 'failed', summary: '2 failed; 9 passed' },
        { ts: at(today, '11:02'), cmd: 'cargo test -p workspace-core', status: 'passed', summary: '41 passed; 0 failed' },
      ],
    }),
  });
  links.push({ src: e1.id, dst: tIngest.id, rel: 'logs' });

  const e2 = add({
    kind: 'entry', source: 'claude_code', source_ref: `sess-ui#${today}`, status: 'live', project: 'workspace', tags: ['샘플', '화면'],
    title: '일지 화면 속성 패널과 태그 입력',
    start_at: at(today, '14:03'), end_at: at(today, '15:26'), local_date: today,
    locked_fields: ['body_md', 'tags'],
    body_md: [
      '## 요약',
      '속성 패널에서 시간, 태그, 프로젝트를 고칠 수 있게 했다. (직접 다듬은 문장)',
      '',
      '## 한 일',
      '- 태그 칩 입력: Enter/쉼표로 추가, Backspace로 삭제, `/tags` 자동완성',
      '- 시간 범위는 주인 시간대로 보여주고 UTC로 저장',
      '',
      '## 남은 일',
      '- 연결 태스크 선택',
    ].join('\n'),
    pending_md: [
      '## 요약',
      '속성 패널에 연결 태스크 선택을 추가하고 이력 복원 대화상자를 붙였다.',
      '',
      '## 한 일',
      '- `logs` 링크로 칸과 태스크 연결',
      '- 이력 목록과 복원',
    ].join('\n'),
    facts: facts(today, 'sess-ui', [['14:03', '14:51'], ['15:02', '15:26']], {
      prompts: [
        { ts: at(today, '14:03'), text: '속성 패널 컴포넌트를 만들어줘. 태그 입력은 칩 형태로.' },
        { ts: at(today, '15:02'), text: '연결 태스크도 고를 수 있게 해줘' },
      ],
      files: [
        { path: 'web/src/components/PropertiesPanel.svelte', edits: 9, via: 'tool' },
        { path: 'web/src/components/TagInput.svelte', edits: 7, via: 'tool' },
      ],
      commands: [
        { ts: at(today, '14:40'), cmd: 'npm run check', desc: 'svelte-check', status: 'ok' },
        { ts: at(today, '15:20'), cmd: 'npm run build', desc: null, status: 'ok' },
      ],
      tests: [{ ts: at(today, '14:45'), cmd: 'npx vitest run', status: 'unknown', summary: null }],
    }),
  });
  links.push({ src: e2.id, dst: tJournal.id, rel: 'logs' });

  add({
    kind: 'entry', source: 'manual', status: 'final', tags: ['샘플', '회의'],
    title: '주간 정리 메모',
    start_at: at(today, '17:05'), end_at: at(today, '17:35'), local_date: today,
    body_md: '- 접기 로직은 거의 끝. 벤치마크만 남음\n- 다음 주는 **한국어 검색**부터\n- 참고: [[검색 설계]]',
  });

  add({
    kind: 'entry', source: 'claude_code', source_ref: `sess-q#${today}`, status: 'trivial', project: 'dotfiles', tags: ['샘플'],
    title: 'tmux 설정에서 prefix 키 바꾸는 법',
    start_at: at(today, '13:20'), end_at: at(today, '13:22'), local_date: today,
    body_md: '## 요약\n`set -g prefix C-a` 로 바꾸면 된다고 안내했다.',
    facts: facts(today, 'sess-q', [['13:20', '13:22']], {
      project: 'dotfiles',
      git: { root_name: 'dotfiles', branch: 'main', start_sha: null, end_sha: null, commits: [] },
      prompts: [{ ts: at(today, '13:20'), text: 'tmux prefix 키를 Ctrl-a로 바꾸려면?' }],
      has_narrative: false,
    }),
  });

  // ---- journal: earlier days ----
  const e5 = add({
    kind: 'entry', source: 'claude_code', source_ref: `sess-schema#${yesterday}`, status: 'final', project: 'workspace', tags: ['샘플', '서버'],
    title: 'item 테이블 스키마와 FTS5 트리거',
    start_at: at(yesterday, '10:10'), end_at: at(yesterday, '12:30'), local_date: yesterday,
    body_md: '## 요약\n`item` 테이블과 FTS5 `trigram` 색인, 동기화 트리거를 만들었다.\n\n## 한 일\n- 마이그레이션 0001\n- 회의록 검색 시험: `회의록`은 trigram, `회의`는 LIKE\n\n## 테스트\n`cargo test -p workspace-server` 12개 통과 (도구 출력 기준).',
    facts: facts(yesterday, 'sess-schema', [['10:10', '12:30']], {
      files: [{ path: 'crates/server/migrations/0001_init.sql', edits: 8, via: 'tool' }],
      commands: [{ ts: at(yesterday, '12:10'), cmd: 'cargo test -p workspace-server', desc: null, status: 'ok' }],
      tests: [{ ts: at(yesterday, '12:10'), cmd: 'cargo test -p workspace-server', status: 'passed', summary: '12 passed; 0 failed' }],
      prompts: [{ ts: at(yesterday, '10:10'), text: 'item 테이블과 FTS5 trigram 색인 마이그레이션을 써줘' }],
    }),
  });
  links.push({ src: e5.id, dst: tSchema.id, rel: 'logs' });
  add({
    kind: 'entry', source: 'claude_code', source_ref: `sess-late#${yesterday}`, status: 'final', project: 'workspace', tags: ['샘플', '버그'],
    title: '로그인 쿠키가 HTTP에서 유지되지 않는 버그',
    work_state: 'doing',
    start_at: at(yesterday, '23:40'), end_at: at(yesterday, '25:15'), local_date: yesterday,
    body_md: '## 요약\n`Secure` 속성이 항상 켜져 있어 HTTP에서 쿠키가 버려졌다. 설정값으로 바꿨다.\n\n## 남은 일\n- 완성 단계에서 다시 켜기',
    facts: facts(yesterday, 'sess-late', [['23:40', '25:15']], {
      files: [{ path: 'crates/server/src/auth.rs', edits: 4, via: 'tool' }],
      prompts: [{ ts: at(yesterday, '23:40'), text: '로그인해도 바로 풀려. 쿠키 확인해줘' }],
    }),
  });
  for (const [off, title, a, b, work_state = null] of [
    [-3, 'kjko-workspace-hook 보관함 파일 잠금', '13:00', '15:40'],
    [-4, '비밀값 가리기 패턴 정리', '09:30', '11:10', 'todo'],
    [-4, '훅 지연 측정', '14:00', '14:50', 'cancelled'],
    [-7, '플러그인 포장과 enable 명령', '10:00', '12:20'],
  ]) {
    const date = addDays(today, off);
    add({
      kind: 'entry', source: 'claude_code', source_ref: `sess${off}-${a}#${date}`, status: 'final', project: 'workspace', tags: ['샘플', '훅'],
      title, start_at: at(date, a), end_at: at(date, b), local_date: date, work_state,
      body_md: `## 요약\n${title} 작업을 했다.`,
      facts: facts(date, `sess${off}-${a}`, [[a, b]], { prompts: [{ ts: at(date, a), text: title }] }),
    });
  }

  // ---- more projects, shaped like a real history: a folder per project, a few sessions each, a session
  // running over several days (one entry per day), most of it imported and without a narrative ----
  /** @type {Map<string, string>} */
  const roots = new Map([['workspace', '/home/owner/work/workspace'], ['dotfiles', '/home/owner/dotfiles'], ['old-experiments', '/home/owner/tmp/old-experiments']]);
  /** @type {Map<string, string>} */
  const capture = new Map([['workspace', 'on'], ['dotfiles', 'off'], ['old-experiments', 'off']]);
  /** @type {Map<string, {title: string | null, origin: string}>} */
  const sessionMeta = new Map([
    ['sess-fold', { title: '세션 이벤트를 일지 칸으로 접는 로직 구현', origin: 'live' }],
    ['sess-ui', { title: '일지 화면 속성 패널과 태그 입력', origin: 'live' }],
  ]);
  let seed = 7;
  const rnd = (n) => {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    return seed % n;
  };
  // [project, root, capture, files, sessions: [title, first day offset, day offsets, minutes a day, narrative, origin, branch]]
  const MORE = [
    ['blog-engine', '/home/owner/work/blog-engine', 'on', ['src/render/markdown.ts', 'src/build.ts', 'src/feed/rss.ts', 'templates/post.html', 'src/assets/images.ts'], [
      ['마크다운 렌더링 파이프라인 다시 짜기', -64, [0, 1, 2, 5, 6], 95, false, 'import', 'main'],
      ['RSS 피드와 사이트맵 생성', -47, [0, 1], 60, false, 'import', 'feature/rss'],
      ['이미지 최적화 빌드 단계 추가', -31, [0, 2, 3], 80, true, 'import', 'main'],
      ['다크 모드 스타일 정리', -12, [0], 45, true, 'live', 'main'],
    ]],
    ['home-infra', '/home/owner/infra/home-infra', 'on', ['ansible/site.yml', 'ansible/roles/backup/tasks/main.yml', 'docker/compose.yml', 'scripts/renew-cert.sh'], [
      ['백업 서버 Ansible 역할 만들기', -58, [0, 1, 3, 4, 7, 8, 13], 70, false, 'import', 'main'],
      ['인증서 자동 갱신 스크립트', -33, [0], 35, false, 'import', 'main'],
      ['Docker Compose 로 모니터링 스택 올리기', -16, [0, 1, 2], 110, true, 'mixed', 'monitoring'],
    ]],
    ['photo-sorter', '/home/owner/work/photo-sorter', 'off', ['sorter/exif.py', 'sorter/dedupe.py', 'tests/test_dedupe.py', 'README.md'], [
      ['EXIF 날짜로 사진 폴더 나누기', -52, [0, 1], 85, false, 'import', 'main'],
      ['중복 사진 찾기 (지각 해시)', -40, [0, 2, 3, 4], 100, false, 'import', 'dedupe'],
    ]],
    ['tax-helper', '/home/owner/work/tax-helper', null, ['parse/hometax.py', 'report/summary.py', 'tests/test_parse.py'], [
      ['홈택스 엑셀 내려받은 파일 파서', -69, [0, 1, 2], 75, false, 'import', 'main'],
      [null, -44, [0], 20, false, 'import', 'main'],
    ]],
    ['rss-reader', '/home/owner/work/rss-reader', 'on', ['app/src/feed.rs', 'app/src/store.rs', 'app/src/ui/list.rs', 'Cargo.toml'], [
      ['피드 가져오기와 중복 제거', -38, [0, 1, 2, 3], 90, false, 'import', 'main'],
      ['읽음 상태 동기화', -24, [0, 1], 65, false, 'import', 'sync'],
      ['목록 화면 키보드 이동', -10, [0, 1], 55, true, 'live', 'main'],
    ]],
    ['keymap', '/home/owner/dotfiles/keymap', null, ['keymap.c', 'rules.mk'], [
      ['한영 전환 키와 레이어 정리', -27, [0], 50, false, 'import', 'main'],
    ]],
    ['budget-sheet', '/home/owner/work/budget-sheet', 'off', ['import/card.py', 'import/bank.py', 'sheet/monthly.py', 'tests/test_card.py'], [
      ['카드 명세서 가져오기', -66, [0, 1, 4], 60, false, 'import', 'main'],
      ['월별 요약 시트 만들기', -50, [0, 1, 2, 3, 6, 7, 9, 10], 85, false, 'import', 'main'],
      ['은행 거래 내역 형식 추가', -21, [0, 1], 70, false, 'import', 'bank'],
    ]],
    ['paper-notes', '/home/owner/notes/paper-notes', null, ['notes/attention.md', 'notes/retrieval.md', 'tools/bib.py'], [
      ['논문 메모 양식과 참고문헌 도구', -35, [0, 1], 40, false, 'import', 'main'],
      [null, -19, [0], 15, false, 'import', 'main'],
    ]],
    ['ml-playground', '/home/owner/work/ml-playground', 'pending', ['train.py', 'data/loader.py', 'eval/metrics.py', 'configs/base.yaml', 'notebooks/explore.ipynb'], [
      ['데이터 로더 병목 찾기', -61, [0, 1, 2], 120, false, 'import', 'main'],
      ['평가 지표 스크립트 정리', -45, [0, 3], 75, false, 'import', 'eval'],
      ['학습률 스케줄 실험', -29, [0, 1, 2, 3, 4, 7, 8, 11], 100, false, 'import', 'lr-sweep'],
      ['혼합 정밀도 학습 켜기', -14, [0, 1], 90, true, 'live', 'amp'],
    ]],
    ['recipe-box', '/home/owner/work/recipe-box', null, ['src/pages/recipe.tsx', 'src/lib/units.ts', 'src/lib/units.test.ts'], [
      ['단위 환산과 인분 조절', -42, [0, 1], 55, false, 'import', 'main'],
    ]],
    ['wiki-export', '/home/owner/work/wiki-export', null, ['export/confluence.py', 'export/markdown.py', 'tests/test_tables.py'], [
      ['위키 문서를 마크다운으로 내보내기', -56, [0, 1, 2, 3], 80, false, 'import', 'main'],
      ['표와 첨부 파일 처리', -36, [0, 1, 4], 65, false, 'import', 'tables'],
    ]],
    ['backup-scripts', '/home/owner/infra/backup-scripts', 'on', ['restic/run.sh', 'restic/prune.sh', 'systemd/backup.timer'], [
      ['restic 백업과 보존 규칙', -54, [0, 1], 45, false, 'import', 'main'],
      ['복구 연습 절차 적기', -22, [0], 30, false, 'import', 'main'],
    ]],
  ];
  const STATES_FOR = { '다크 모드 스타일 정리': 'doing', '목록 화면 키보드 이동': 'doing', '혼합 정밀도 학습 켜기': 'todo', '이미지 최적화 빌드 단계 추가': 'done' };
  if (!SMALL) for (const [project, root, cap, files, sessions] of MORE) {
    roots.set(project, root);
    if (cap) capture.set(project, cap);
    sessions.forEach(([title, first, dayOffsets, minutes, narrative, origin, branch], si) => {
      const sid = `sess-${project}-${si + 1}`;
      sessionMeta.set(sid, { title, origin });
      dayOffsets.forEach((off, di) => {
        const date = addDays(today, first + off);
        const startH = 9 + rnd(9);
        const len = Math.max(10, minutes - 20 + rnd(41));
        const a = `${pad(startH)}:${pad(rnd(6) * 10)}`;
        const endMin = startH * 60 + Number(a.slice(3)) + len;
        const b = `${pad(Math.floor(endMin / 60))}:${pad(endMin % 60)}`;
        const last = di === dayOffsets.length - 1;
        const touched = files.slice(0, 1 + rnd(files.length)).map((path) => ({ path, edits: 1 + rnd(9), via: 'tool' }));
        const nTests = rnd(3);
        const label = title ?? '짧은 질문';
        add({
          kind: 'entry', source: 'claude_code', source_ref: `${sid}#${date}`, status: title ? 'final' : 'trivial', project, tags: ['샘플'],
          title: label, start_at: at(date, a), end_at: at(date, b), local_date: date,
          work_state: last ? (STATES_FOR[label] ?? null) : null,
          body_md: narrative
            ? `## 요약\n${label} 작업의 ${di + 1}일차. ${touched[0].path} 를 중심으로 고쳤다.\n\n## 한 일\n- ${touched.map((f) => `\`${f.path}\``).join(', ')} 수정\n\n## 남은 일\n- 다음 날 이어서`
            : `${touched[0].path} 를 고쳤습니다. 변경 내용은 위와 같습니다.`,
          facts: facts(date, sid, [[a, b]], {
            project,
            git: { root_name: project, branch, start_sha: null, end_sha: null,
                   commits: last && title ? [{ sha: (1000000 + rnd(8999999)).toString(16), subject: `${label}` }] : [] },
            prompts: Array.from({ length: 1 + rnd(4) }, (_, i) => ({ ts: at(date, a), text: i === 0 ? `${label} 해줘` : '이어서 진행해줘' })),
            files: touched,
            commands: Array.from({ length: rnd(5) }, () => ({ ts: at(date, a), cmd: 'make check', desc: null, status: 'ok' })),
            tests: Array.from({ length: nTests }, (_, i) => ({ ts: at(date, b), cmd: 'make test', status: i === 0 && nTests > 1 ? 'failed' : 'passed', summary: null })),
            has_narrative: narrative,
          }),
        });
      });
    });
  }
  return { items, links, revisions, add, nextRev: () => ++revSeq, roots, capture, sessionMeta };
}

// ---------------------------------------------------------------------------------------------

function send(res, status, body) {
  if (status === 204 || body === undefined) {
    res.statusCode = status;
    res.end();
    return;
  }
  const text = JSON.stringify(body);
  res.statusCode = status;
  res.setHeader('Content-Type', 'application/json; charset=utf-8');
  res.setHeader('Cache-Control', 'no-store');
  res.end(text);
}
const err = (res, status, code, message) => send(res, status, { error: code, message });

function readBody(req) {
  return new Promise((resolve) => {
    let data = '';
    req.on('data', (c) => (data += c));
    req.on('end', () => {
      if (!data) return resolve({});
      try {
        resolve(JSON.parse(data));
      } catch {
        resolve(null);
      }
    });
  });
}

const EDITABLE = ['kind', 'title', 'body_md', 'parent_id', 'start_at', 'end_at', 'all_day', 'local_date', 'status',
  'progress', 'project', 'tags', 'props', 'source', 'sort_key', 'work_state'];
const LOCKABLE = ['title', 'body_md', 'start_at', 'end_at', 'project', 'tags'];
const TIME_FIELDS = ['start_at', 'end_at'];

/** ItemLite: the item without body and facts (GET /items?lite=true and search results). */
function lite(item) {
  const { body_md: _b, facts: _f, ...rest } = item;
  return rest;
}
/** Field equality as the server sees it: timestamps compare as instants, everything else by value. */
function sameValue(key, a, b) {
  if (TIME_FIELDS.includes(key) && a && b) return Date.parse(a) === Date.parse(b);
  return JSON.stringify(a) === JSON.stringify(b);
}

export function createMockHandler(opts = {}) {
  const today = opts.today ?? process.env.KJKO_MOCK_TODAY ?? journalDateOf(Date.now());
  const state = buildState(today, opts.small === true);
  const { items, links, revisions } = state;
  const live = () => [...items.values()].filter((i) => !i.deleted_at);
  const noteRef = (name) => `project-note:${name}`;
  const isNote = (i) => typeof i.source_ref === 'string' && i.source_ref.startsWith('project-note:');

  // ---- projects: everything is derived from the items, as on the real server ----
  const stampOf = (e) => e.end_at ?? e.start_at;
  function projectSummary(name) {
    // '' is the group of items without a project (day notes do not count).
    const mine = live().filter((i) => (name === '' ? !i.project && i.kind !== 'day' : i.project === name));
    const entries = mine.filter((i) => i.kind === 'entry');
    const starts = entries.map((e) => e.start_at).filter(Boolean).sort();
    const ends = entries.map(stampOf).filter(Boolean).sort();
    const work_states = { todo: 0, doing: 0, done: 0, cancelled: 0 };
    for (const i of mine) if (i.work_state) work_states[i.work_state] += 1;
    const latest = [...entries].sort((a, b) => ((stampOf(a) ?? '') < (stampOf(b) ?? '') ? 1 : -1))[0];
    return {
      name,
      count: mine.length,
      root: state.roots.get(name) ?? null,
      sessions: new Set(entries.map((e) => e.facts?.session_id).filter(Boolean)).size,
      entries: entries.length,
      active_minutes: entries.reduce((s, e) => s + activeMinutes(e), 0),
      first_at: starts[0] ?? null,
      last_at: ends[ends.length - 1] ?? null,
      capture_state: state.capture.get(name) ?? null,
      work_states,
      last_title: latest ? (state.sessionMeta.get(latest.facts?.session_id)?.title ?? latest.title) || null : null,
    };
  }
  function projectNames() {
    const names = new Set(live().map((i) => i.project).filter(Boolean));
    // A project the capture list knows is listed even before it has an item.
    for (const name of state.capture.keys()) names.add(name);
    if (live().some((i) => !i.project && i.kind !== 'day')) names.add('');
    return [...names];
  }
  const inProject = (i, name) => (name === '' ? !i.project && i.kind !== 'day' : i.project === name);
  function sessionSummaries(name) {
    const bySession = new Map();
    for (const e of live()) {
      if (e.kind !== 'entry' || !inProject(e, name) || !e.facts?.session_id) continue;
      const list = bySession.get(e.facts.session_id) ?? [];
      list.push(e);
      bySession.set(e.facts.session_id, list);
    }
    const out = [];
    for (const [session_id, list] of bySession) {
      list.sort((a, b) => ((a.start_at ?? '') < (b.start_at ?? '') ? -1 : 1));
      const meta = state.sessionMeta.get(session_id);
      const told = [...list].reverse().find((e) => e.facts.has_narrative);
      const summary = told ? (/##\s*요약\s*\n+([^\n]+)/.exec(told.body_md)?.[1] ?? null) : null;
      const files = new Set();
      const counts = { prompts: 0, files: 0, commands: 0, tests_passed: 0, tests_failed: 0, commits: 0 };
      for (const e of list) {
        counts.prompts += e.facts.prompts.length;
        counts.commands += e.facts.commands.length;
        counts.commits += e.facts.git.commits.length;
        for (const f of e.facts.files) files.add(f.path);
        for (const t of e.facts.tests) {
          if (t.status === 'passed') counts.tests_passed += 1;
          else if (t.status === 'failed') counts.tests_failed += 1;
        }
      }
      counts.files = files.size;
      out.push({
        session_id,
        title: meta?.title ?? null,
        summary,
        first_at: list[0].start_at,
        last_at: stampOf(list[list.length - 1]),
        active_minutes: list.reduce((s, e) => s + activeMinutes(e), 0),
        days: [...new Set(list.map((e) => e.local_date))],
        origin: meta?.origin ?? 'live',
        has_narrative: list.some((e) => e.facts.has_narrative),
        counts,
        branch: list[list.length - 1].facts.git.branch ?? null,
        entries: list.map(lite),
      });
    }
    return out.sort((a, b) => ((a.last_at ?? '') < (b.last_at ?? '') ? 1 : -1));
  }
  function topFiles(name) {
    const byPath = new Map();
    for (const e of live()) {
      if (e.kind !== 'entry' || !inProject(e, name) || !e.facts) continue;
      for (const f of e.facts.files) {
        const row = byPath.get(f.path) ?? { path: f.path, edits: 0, ids: new Set() };
        row.edits += f.edits;
        row.ids.add(e.facts.session_id);
        byPath.set(f.path, row);
      }
    }
    return [...byPath.values()].sort((a, b) => b.edits - a.edits).slice(0, 10).map((r) => ({ path: r.path, edits: r.edits, sessions: r.ids.size }));
  }
  const clone = (x) => JSON.parse(JSON.stringify(x));

  function activeMinutes(entry) {
    if (entry.facts) return entry.facts.active_minutes;
    if (entry.start_at && entry.end_at) return Math.round((Date.parse(entry.end_at) - Date.parse(entry.start_at)) / 60000);
    return 0;
  }

  function wouldCycle(src, dst) {
    // src depends on dst. A cycle appears if dst already (transitively) depends on src.
    const seen = new Set();
    const stack = [dst];
    while (stack.length) {
      const cur = stack.pop();
      if (cur === src) return true;
      if (seen.has(cur)) continue;
      seen.add(cur);
      for (const l of links) if (l.rel === 'depends_on' && l.src === cur) stack.push(l.dst);
    }
    return false;
  }

  function search(q) {
    const text = (q.get('q') ?? '').normalize('NFC').trim();
    const kind = q.get('kind');
    const tag = q.get('tag');
    const project = q.get('project');
    const source = q.get('source');
    const from = q.get('from');
    const to = q.get('to');
    const terms = text ? text.split(/\s+/) : [];
    const results = [];
    for (const it of live()) {
      if (kind && it.kind !== kind) continue;
      if (tag && !it.tags.includes(tag)) continue;
      if (project && it.project !== project) continue;
      if (source && it.source !== source) continue;
      const day = it.local_date ?? journalDateOf(Date.parse(it.updated_at));
      if (from && day < from) continue;
      if (to && day > to) continue;
      const hay = `${it.title}\n${it.body_md}`;
      const lower = hay.toLowerCase();
      let needles = [];
      if (text) {
        if (lower.includes(text.toLowerCase())) needles = [text];
        else if (terms.every((t) => lower.includes(t.toLowerCase()))) needles = terms;
        else continue;
      }
      results.push({ item: it, snippet: makeSnippet(hay, needles), day });
    }
    results.sort((a, b) => (a.day < b.day ? 1 : a.day > b.day ? -1 : 0));
    const limit = Number(q.get('limit') ?? 50);
    const offset = Number(q.get('offset') ?? 0);
    return {
      // `date` is the day the result is filed under: local_date, or the journal day of updated_at.
      results: results.slice(offset, offset + limit).map(({ item, snippet, day }) => ({ item: lite(item), snippet, date: day })),
      total: results.length,
    };
  }

  function makeSnippet(hay, needles) {
    const flat = hay.replace(/\s+/g, ' ');
    if (!needles.length) return flat.slice(0, 120);
    const lower = flat.toLowerCase();
    const first = Math.max(0, lower.indexOf(needles[0].toLowerCase()));
    const start = Math.max(0, first - 30);
    let piece = flat.slice(start, start + 140);
    for (const n of needles) {
      const re = new RegExp(n.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'gi');
      piece = piece.replace(re, (m) => `\u0001${m}\u0002`);
    }
    return (start > 0 ? '…' : '') + piece + (start + 140 < flat.length ? '…' : '');
  }

  return async function handler(req, res, next) {
    const url = new URL(req.url ?? '/', 'http://mock.local');
    if (!url.pathname.startsWith('/api/v1/')) return next();
    const path = url.pathname.slice('/api/v1'.length);
    const method = req.method ?? 'GET';
    const q = url.searchParams;
    const seg = path.split('/').filter(Boolean).map(decodeURIComponent);
    const authed = /(?:^|;\s*)kjko_mock=1/.test(req.headers.cookie ?? '');

    // ---- auth ----
    if (path === '/auth/login' && method === 'POST') {
      const body = await readBody(req);
      if (!body?.username || !body?.password || body.password === 'wrong') {
        return err(res, 401, 'invalid_credentials', 'invalid credentials');
      }
      res.setHeader('Set-Cookie', 'kjko_mock=1; Path=/; HttpOnly; SameSite=Lax');
      return send(res, 200, { username: String(body.username) });
    }
    if (!authed) return err(res, 401, 'unauthorized', 'login required');
    if (path === '/auth/logout' && method === 'POST') {
      res.setHeader('Set-Cookie', 'kjko_mock=; Path=/; Max-Age=0');
      return send(res, 204);
    }
    if (path === '/me' && method === 'GET') {
      return send(res, 200, { username: 'owner', tz: 'Asia/Seoul', day_boundary_hour: DAY_BOUNDARY_HOUR, today });
    }

    // ---- items ----
    if (seg[0] === 'items') {
      if (seg.length === 1 && method === 'GET') {
        let list = [...items.values()];
        if (q.get('include_deleted') !== 'true') list = list.filter((i) => !i.deleted_at);
        for (const key of ['kind', 'project', 'status']) {
          const v = q.get(key);
          if (v) list = list.filter((i) => i[key] === v);
        }
        const tag = q.get('tag');
        if (tag) list = list.filter((i) => i.tags.includes(tag));
        const ws = q.get('work_state');
        if (ws === 'any') list = list.filter((i) => i.work_state !== null);
        else if (ws === 'none') list = list.filter((i) => i.work_state === null);
        else if (ws && !WORK_STATES.includes(ws)) return err(res, 400, 'bad_request', 'work_state must be todo, doing, done, cancelled, any or none');
        else if (ws) list = list.filter((i) => i.work_state === ws);
        const parent = q.get('parent_id');
        if (parent) list = list.filter((i) => (parent === 'root' ? i.parent_id === null : i.parent_id === parent));
        const title = q.get('title');
        if (title !== null) list = list.filter((i) => i.title === title.normalize('NFC').trim());
        list.sort((a, b) => (a.sort_key ?? 1e9) - (b.sort_key ?? 1e9) || (a.created_at < b.created_at ? -1 : 1));
        const isLite = q.get('lite') === 'true';
        const offset = Number(q.get('offset') ?? 0);
        const limit = Math.min(5000, Number(q.get('limit') ?? (isLite ? 5000 : 500)));
        const slice = list.slice(offset, offset + limit);
        return send(res, 200, { items: isLite ? slice.map(lite) : slice });
      }
      if (seg.length === 1 && method === 'POST') {
        const body = await readBody(req);
        if (!body || !['page', 'task', 'block', 'entry', 'day'].includes(body.kind)) {
          return err(res, 422, 'validation', 'kind is required');
        }
        if (body.source === 'claude_code') return err(res, 422, 'validation', '세션 칸은 수집으로만 만들어집니다.');
        const partial = {};
        for (const k of EDITABLE) if (k in body) partial[k] = body[k];
        if ('work_state' in partial && partial.work_state !== null && !WORK_STATES.includes(partial.work_state)) {
          return err(res, 422, 'validation', 'work_state must be todo, doing, done, cancelled or null');
        }
        if (partial.kind === 'task') {
          if (partial.status != null && !WORK_STATES.includes(partial.status)) return err(res, 422, 'validation', 'bad task status');
          partial.status ??= partial.work_state ?? 'todo';
          partial.work_state = partial.status;
          partial.progress ??= 0;
        }
        if ((partial.kind === 'entry' || partial.kind === 'day') && !partial.local_date && !partial.start_at) partial.local_date = today;
        if (partial.kind === 'day') {
          // One day note per date: the second POST answers 409 with the existing note.
          const existing = live().find((i) => i.kind === 'day' && i.local_date === partial.local_date);
          if (existing) return send(res, 409, { error: 'conflict', message: '이 날짜에는 이미 하루 메모가 있습니다.', current: existing });
        }
        return send(res, 201, state.add(partial));
      }
      const item = items.get(seg[1]);
      if (!item) return err(res, 404, 'not_found', 'no such item');
      if (seg.length === 2 && method === 'GET') {
        return send(res, 200, {
          item,
          links_out: links.filter((l) => l.src === item.id),
          links_in: links.filter((l) => l.dst === item.id),
        });
      }
      if (seg.length === 2 && method === 'PATCH') {
        const body = await readBody(req);
        if (!body) return err(res, 400, 'bad_request', 'invalid json');
        // If-Match is optional; `*`, quotes and a W/ prefix are tolerated.
        const ifMatch = String(req.headers['if-match'] ?? '').replace(/^W\//, '').replace(/^"|"$/g, '');
        if (ifMatch && ifMatch !== '*' && Date.parse(ifMatch) !== Date.parse(item.updated_at)) {
          return send(res, 409, { error: 'conflict', message: '다른 곳에서 먼저 수정되었습니다.', current: item });
        }
        if (body.start_at && body.end_at && Date.parse(body.end_at) < Date.parse(body.start_at)) {
          return err(res, 422, 'validation', 'end_at is before start_at');
        }
        if ('work_state' in body && body.work_state !== null && !WORK_STATES.includes(body.work_state)) {
          return err(res, 422, 'validation', 'work_state must be todo, doing, done, cancelled or null');
        }
        if (item.kind === 'task') {
          // status and work_state are one value on a task: setting either sets both, and it cannot be cleared.
          const want = 'work_state' in body ? body.work_state : body.status;
          if ('work_state' in body || 'status' in body) {
            if (!WORK_STATES.includes(want)) return err(res, 422, 'validation', 'a task always has a state');
            body.status = want;
            body.work_state = want;
          }
        }
        // Only fields whose value differs count; a PATCH that changes nothing writes no revision.
        const changedKeys = [...EDITABLE, 'locked_fields', 'pending_md'].filter(
          (k) => k in body && k !== 'kind' && k !== 'source' && !sameValue(k, item[k], body[k]),
        );
        if (changedKeys.length === 0) return send(res, 200, item);
        const revs = revisions.get(item.id) ?? [];
        revs.unshift({ id: state.nextRev(), rev_at: stamp(), actor: 'user', snapshot: clone(item) });
        revisions.set(item.id, revs);
        for (const k of changedKeys) {
          // locked_fields may only be shortened to hand fields back; pending_md may only be dismissed.
          if (k === 'locked_fields') {
            item.locked_fields = (Array.isArray(body[k]) ? body[k] : []).filter((f) => LOCKABLE.includes(f));
            continue;
          }
          if (k === 'pending_md' && body[k] !== null) continue;
          item[k] = body[k];
          if (k === 'work_state') item.work_state_at = body[k] === null ? null : stamp();
          if (item.source === 'claude_code' && LOCKABLE.includes(k) && !item.locked_fields.includes(k)) {
            item.locked_fields.push(k);
          }
        }
        if ('start_at' in body && item.kind !== 'day' && item.start_at && !('local_date' in body)) {
          item.local_date = journalDateOf(Date.parse(item.start_at));
        }
        item.updated_at = stamp();
        return send(res, 200, item);
      }
      if (seg.length === 2 && method === 'DELETE') {
        // The whole parent_id subtree goes to the trash with the same deleted_at.
        if (!item.deleted_at) {
          const when = stamp();
          const ids = new Set([item.id]);
          for (let grew = true; grew; ) {
            grew = false;
            for (const it of items.values()) {
              if (it.parent_id && ids.has(it.parent_id) && !ids.has(it.id) && !it.deleted_at) {
                ids.add(it.id);
                grew = true;
              }
            }
          }
          for (const id of ids) items.get(id).deleted_at = when;
        }
        return send(res, 204);
      }
      if (seg[2] === 'restore' && method === 'POST') {
        // Descendants deleted together with it (same deleted_at) come back; earlier ones stay.
        const when = item.deleted_at;
        if (when) for (const it of items.values()) if (it.deleted_at === when) it.deleted_at = null;
        item.updated_at = stamp();
        return send(res, 200, item);
      }
      if (seg[2] === 'revisions' && seg.length === 3 && method === 'GET') {
        return send(res, 200, { revisions: revisions.get(item.id) ?? [] });
      }
      if (seg[2] === 'revisions' && seg[4] === 'restore' && method === 'POST') {
        const revs = revisions.get(item.id) ?? [];
        const rev = revs.find((r) => String(r.id) === seg[3]);
        if (!rev) return err(res, 404, 'not_found', 'no such revision');
        revs.unshift({ id: state.nextRev(), rev_at: stamp(), actor: 'user', snapshot: clone(item) });
        revisions.set(item.id, revs);
        const keep = { id: item.id, created_at: item.created_at };
        Object.assign(item, clone(rev.snapshot), keep, { updated_at: stamp(), deleted_at: null });
        return send(res, 200, item);
      }
      if (seg[2] === 'merge-pending' && method === 'POST') {
        if (item.pending_md) {
          item.body_md = `${item.body_md.replace(/\s+$/, '')}\n\n---\n\n${item.pending_md}`;
          item.pending_md = null;
          item.updated_at = stamp();
        }
        return send(res, 200, item);
      }
    }

    // ---- links / tags / projects ----
    if (path === '/links' && method === 'PUT') {
      const body = await readBody(req);
      if (!body?.src || !body?.dst || !body?.rel) return err(res, 422, 'validation', 'src, dst, rel are required');
      if (body.rel === 'depends_on' && (body.src === body.dst || wouldCycle(body.src, body.dst))) {
        return err(res, 409, 'cycle', 'dependency cycle');
      }
      if (!links.some((l) => l.src === body.src && l.dst === body.dst && l.rel === body.rel)) {
        links.push({ src: body.src, dst: body.dst, rel: body.rel });
      }
      return send(res, 204);
    }
    if (path === '/links' && method === 'DELETE') {
      const i = links.findIndex((l) => l.src === q.get('src') && l.dst === q.get('dst') && l.rel === q.get('rel'));
      if (i >= 0) links.splice(i, 1);
      return send(res, 204);
    }
    if (path === '/tags' && method === 'GET') {
      const counts = new Map();
      for (const it of live()) for (const t of it.tags) counts.set(t, (counts.get(t) ?? 0) + 1);
      const tags = [...counts.entries()].sort((a, b) => b[1] - a[1]).map(([name, count], i) => ({ id: i + 1, name, color: null, count }));
      return send(res, 200, { tags });
    }
    if (path === '/projects' && method === 'GET') {
      const projects = projectNames().map(projectSummary).sort((a, b) => (a.last_at === b.last_at ? (a.name < b.name ? -1 : 1) : (a.last_at ?? '') < (b.last_at ?? '') ? 1 : -1));
      return send(res, 200, { projects });
    }
    if (seg[0] === 'projects' && seg.length >= 2) {
      const name = seg[1] === '~none' ? '' : seg[1];
      if (!live().some((i) => inProject(i, name))) return err(res, 404, 'not_found', 'no such project');
      if (seg.length === 2 && method === 'GET') {
        return send(res, 200, {
          project: projectSummary(name),
          sessions: sessionSummaries(name),
          items: live()
            .filter((i) => inProject(i, name) && !isNote(i) && (i.kind !== 'entry' || !i.facts?.session_id))
            .sort((a, b) => (a.sort_key ?? 1e9) - (b.sort_key ?? 1e9) || (a.created_at < b.created_at ? -1 : 1))
            .map(lite),
          top_files: topFiles(name),
          note: live().find((i) => i.source_ref === noteRef(name)) ?? null,
        });
      }
      if (seg[2] === 'note' && method === 'PUT') {
        const body = await readBody(req);
        if (typeof body?.body_md !== 'string') return err(res, 422, 'validation', 'body_md is required');
        let note = live().find((i) => i.source_ref === noteRef(name));
        if (!note) note = state.add({ kind: 'page', title: `${name} 프로젝트 메모`, project: name || null, source_ref: noteRef(name), body_md: body.body_md });
        else if (note.body_md !== body.body_md) {
          note.body_md = body.body_md;
          note.updated_at = stamp();
        }
        return send(res, 200, note);
      }
      if (seg[2] === 'rename' && method === 'POST') {
        const body = await readBody(req);
        const to = typeof body?.to === 'string' ? body.to.normalize('NFC').trim() : '';
        if (!to) return err(res, 422, 'validation', 'to is required');
        // Renaming onto an existing project merges the two.
        if (to === name) return send(res, 200, { project: projectSummary(name), moved: 0, merged: false });
        const merged = live().some((i) => i.project === to);
        const keepNote = live().some((n) => n.source_ref === noteRef(to));
        let moved = 0;
        for (const it of items.values()) {
          if (it.project !== name) continue;
          it.project = to;
          moved += 1;
          if (it.facts) it.facts.project = to;
          // The note follows unless the new name has one already; then it stays as a plain page.
          if (it.source_ref === noteRef(name)) it.source_ref = keepNote ? null : noteRef(to);
        }
        if (!state.roots.has(to) && state.roots.has(name)) state.roots.set(to, state.roots.get(name));
        if (!state.capture.has(to) && state.capture.has(name)) state.capture.set(to, state.capture.get(name));
        state.capture.delete(name);
        return send(res, 200, { project: projectSummary(to), moved, merged });
      }
    }

    // ---- views ----
    if (seg[0] === 'journal' && method === 'GET') {
      const entries = live().filter((i) => i.kind === 'entry');
      if (seg.length === 2) {
        const date = seg[1] === 'today' ? today : seg[1];
        if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) return err(res, 400, 'bad_request', 'bad date');
        const days = [...new Set(entries.map((e) => e.local_date))].sort();
        return send(res, 200, {
          date,
          day: live().find((i) => i.kind === 'day' && i.local_date === date) ?? null,
          entries: entries.filter((e) => e.local_date === date).sort((a, b) => ((a.start_at ?? '') < (b.start_at ?? '') ? -1 : 1)),
          prev_date: days.filter((d) => d < date).pop() ?? null,
          next_date: days.find((d) => d > date) ?? null,
        });
      }
      const from = q.get('from') ?? '0000-00-00';
      const to = q.get('to') ?? '9999-99-99';
      const byDay = new Map();
      for (const e of entries) {
        if (e.local_date < from || e.local_date > to) continue;
        const d = byDay.get(e.local_date) ?? { date: e.local_date, entry_count: 0, active_minutes: 0, projects: [], trivial_count: 0 };
        d.entry_count += 1;
        if (e.status === 'trivial') d.trivial_count += 1;
        d.active_minutes += activeMinutes(e);
        if (e.project && !d.projects.includes(e.project)) d.projects.push(e.project);
        byDay.set(e.local_date, d);
      }
      return send(res, 200, { days: [...byDay.values()].sort((a, b) => (a.date < b.date ? -1 : 1)) });
    }

    if (path === '/timeline' && method === 'GET') {
      const from = Date.parse(q.get('from') ?? '');
      const to = Date.parse(q.get('to') ?? '');
      if (Number.isNaN(from) || Number.isNaN(to)) return err(res, 400, 'bad_request', 'from and to are required');
      const events = [];
      const overlaps = (a, b) => Date.parse(a) < to && Date.parse(b) > from;
      for (const it of live()) {
        const base = { item_id: it.id, title: it.title, project: it.project, tags: it.tags, status: it.status, work_state: it.work_state, parent_id: it.parent_id };
        if (it.kind === 'block' && it.start_at && it.end_at && overlaps(it.start_at, it.end_at)) {
          events.push({ ...base, event_id: it.id, kind: 'block', start: it.start_at, end: it.end_at, actual: false, editable: true });
        }
        if (it.kind === 'entry') {
          const spans = it.facts?.active_spans?.length ? it.facts.active_spans : it.start_at && it.end_at ? [[it.start_at, it.end_at]] : [];
          const fromFacts = !!it.facts?.active_spans?.length;
          spans.forEach(([a, b], i) => {
            if (!overlaps(a, b)) return;
            events.push({ ...base, event_id: fromFacts ? `${it.id}#${i}` : it.id, kind: 'entry', start: a, end: b, actual: fromFacts, editable: false });
          });
        }
      }
      return send(res, 200, { events });
    }

    if (path === '/gantt' && method === 'GET') {
      const project = q.get('project');
      const tasks = live()
        .filter((i) => i.kind === 'task' && (!project || i.project === project))
        .sort((a, b) => (a.sort_key ?? 1e9) - (b.sort_key ?? 1e9))
        .map((t) => {
          const entries = links
            .filter((l) => l.rel === 'logs' && l.dst === t.id)
            .map((l) => items.get(l.src))
            .filter((e) => e && !e.deleted_at)
            .map((e) => ({ id: e.id, title: e.title, start_at: e.start_at, end_at: e.end_at, local_date: e.local_date, active_minutes: activeMinutes(e) }));
          return {
            id: t.id, title: t.title, parent_id: t.parent_id, start_at: t.start_at, end_at: t.end_at, status: t.status,
            progress: t.progress, project: t.project, tags: t.tags, sort_key: t.sort_key, work_state: t.work_state,
            actual_minutes: entries.reduce((s, e) => s + e.active_minutes, 0), entries,
          };
        });
      const ids = new Set(tasks.map((t) => t.id));
      return send(res, 200, { tasks, links: links.filter((l) => l.rel === 'depends_on' && ids.has(l.src) && ids.has(l.dst)) });
    }

    if (path === '/board' && method === 'GET') {
      const project = q.get('project');
      const tag = q.get('tag');
      const kind = q.get('kind');
      const doneDays = q.get('done_days') === null ? 30 : Number(q.get('done_days'));
      if (!Number.isFinite(doneDays) || doneDays < 0) return err(res, 400, 'bad_request', 'done_days must be 0 or more');
      const onBoard = live().filter((i) => i.work_state !== null);
      const cut = doneDays > 0 ? Date.now() - doneDays * 86400000 : null;
      const columns = {};
      const counts = {};
      for (const st of WORK_STATES) {
        const all = onBoard.filter(
          (i) => i.work_state === st && (!project || i.project === project) && (!tag || i.tags.includes(tag)) && (!kind || i.kind === kind),
        );
        counts[st] = all.length; // totals before the done_days cut
        const shown = cut !== null && (st === 'done' || st === 'cancelled') ? all.filter((i) => Date.parse(i.work_state_at) >= cut) : all;
        columns[st] = shown
          .sort((a, b) => {
            if (a.sort_key !== b.sort_key) return a.sort_key === null ? 1 : b.sort_key === null ? -1 : a.sort_key - b.sort_key;
            return a.work_state_at < b.work_state_at ? 1 : a.work_state_at > b.work_state_at ? -1 : 0;
          })
          .map(lite);
      }
      // The project list ignores the filters, so the filter can always be changed.
      const projects = [...new Set(onBoard.map((i) => i.project).filter(Boolean))].sort();
      return send(res, 200, { columns, counts, projects });
    }

    if (path === '/search' && method === 'GET') return send(res, 200, search(q));

    return err(res, 404, 'not_found', `mock: no route for ${method} ${path}`);
  };
}
