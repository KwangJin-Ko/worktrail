// Walks through every screen against a REAL worktrail server (the built UI as served by `worktrail serve`),
// exercises the main interactions, checks what the server stored, and saves screenshots in light and
// dark theme (real-<name>.png and real-<name>-dark.png).
//
//   WORKTRAIL_BASE=http://127.0.0.1:8787 WORKTRAIL_PASSWORD=... npm run shots:real
//
// The run CHANGES DATA (edits entries, creates pages, blocks and tasks, moves dates). Point it at a
// throwaway data directory that was filled with `worktrail seed-demo` on the same day; it looks the sample
// items up by title and stops early when they are missing.
//
// Environment:
//   WORKTRAIL_BASE        server address (default http://127.0.0.1:8787)
//   WORKTRAIL_USER        account name (default owner)
//   WORKTRAIL_PASSWORD    password (required)
//   WORKTRAIL_SHOT_DIR    output folder (default ../docs/screenshots)
//   WORKTRAIL_SHOT_ONLY   comma-separated section names to run (login is always run):
//                    journal,pages,timetable,gantt,search,board,projects,theme,session
//   WORKTRAIL_SHOT_DEBUG  set to print the stack of page errors
// On a machine without Chromium's system libraries or without fonts, point LD_LIBRARY_PATH at unpacked
// libraries and FONTCONFIG_FILE at a fonts.conf that lists a folder with a Korean font.
import { mkdir } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const here = dirname(fileURLToPath(import.meta.url));
const webDir = resolve(here, '..');
const outDir = resolve(process.env.WORKTRAIL_SHOT_DIR ?? join(webDir, '..', 'docs', 'screenshots'));
const BASE = (process.env.WORKTRAIL_BASE ?? 'http://127.0.0.1:8787').replace(/\/+$/, '');
const USER = process.env.WORKTRAIL_USER ?? 'owner';
const PASSWORD = process.env.WORKTRAIL_PASSWORD ?? '';
const ONLY = (process.env.WORKTRAIL_SHOT_ONLY ?? '').split(',').map((s) => s.trim()).filter(Boolean);
const wants = (section) => ONLY.length === 0 || ONLY.includes(section);

if (!PASSWORD) {
  console.error('WORKTRAIL_PASSWORD is required (the password given to `worktrail set-password`).');
  process.exit(2);
}

const results = [];
const problems = [];
const record = (name, ok, detail = '') => {
  results.push({ name, ok, detail });
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${name}${detail ? ` - ${detail}` : ''}`);
};
const assert = (cond, message) => {
  if (!cond) throw new Error(message);
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const WORK_LABEL = { todo: '대기', doing: '진행 중', done: '완료', cancelled: '취소' };

let browser;
try {
  await mkdir(outDir, { recursive: true });
  browser = await chromium.launch();
  const context = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    locale: 'ko-KR',
    timezoneId: 'Asia/Seoul',
    colorScheme: 'light',
  });
  const page = await context.newPage();

  // ---- what counts as a problem ----
  // Any API answer of 400+ that a step did not announce, any console error, page error, failed
  // request or request to another host fails the run.
  const requests = [];
  let expected = []; // [{ status, re }]
  page.on('response', (res) => {
    if (res.status() < 400) return;
    const url = new URL(res.url());
    const req = res.request();
    const hit = expected.find((x) => x.status === res.status() && x.re.test(url.pathname));
    if (hit) hit.seen = (hit.seen ?? 0) + 1;
    else problems.push(`HTTP ${res.status()} ${req.method()} ${url.pathname}${url.search}`);
  });
  page.on('console', (msg) => {
    if (msg.type() !== 'error') return;
    const text = msg.text();
    // The browser logs every 4xx/5xx by itself; those are judged above, with method and path.
    if (/Failed to load resource: the server responded with a status of \d+/.test(text)) return;
    if (tolerateFailed && /Failed to load resource: net::ERR_FAILED/.test(text)) return;
    problems.push(`console: ${text}`);
  });
  page.on('pageerror', (err) => problems.push(`pageerror: ${err.message}${process.env.WORKTRAIL_SHOT_DEBUG ? `\n${err.stack}` : ''}`));
  page.on('request', (req) => {
    const url = new URL(req.url());
    if (url.origin !== BASE) problems.push(`external request: ${req.url()}`);
    else if (url.pathname.startsWith('/api/')) {
      requests.push({ method: req.method(), path: url.pathname + url.search, headers: req.headers(), body: req.postData() });
    }
  });
  let tolerateFailed = null; // a step that cuts the connection on purpose sets a path pattern here
  page.on('requestfailed', (req) => {
    const why = req.failure()?.errorText ?? '';
    if (tolerateFailed && tolerateFailed.test(new URL(req.url()).pathname)) return;
    // The UI cancels superseded GETs on purpose (AbortController while typing or switching days).
    if (why === 'net::ERR_ABORTED' && req.method() === 'GET') return;
    problems.push(`requestfailed: ${req.method()} ${req.url()} ${why}`);
  });
  let dialogAnswer = null; // set by a step that expects window.confirm
  page.on('dialog', async (d) => {
    if (dialogAnswer === null) {
      problems.push(`unexpected dialog: ${d.message()}`);
      await d.dismiss();
      return;
    }
    const accept = dialogAnswer;
    dialogAnswer = null;
    if (accept) await d.accept();
    else await d.dismiss();
  });

  /** Run fn while the given error answers are expected, and require that each was really seen. */
  const expecting = async (rules, fn) => {
    const mine = rules.map(([status, re]) => ({ status, re, seen: 0 }));
    expected.push(...mine);
    try {
      return await fn();
    } finally {
      await sleep(150);
      expected = expected.filter((x) => !mine.includes(x));
      for (const m of mine) if (!m.seen) problems.push(`expected a ${m.status} on ${m.re} but none came`);
    }
  };

  // ---- helpers ----
  const settle = async () => {
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(300);
  };
  /** Save real-<name>.png (light) and real-<name>-dark.png. The app follows the system scheme by default. */
  const shot = async (name) => {
    await settle();
    await page.screenshot({ path: join(outDir, `real-${name}.png`) });
    await page.emulateMedia({ colorScheme: 'dark' });
    await settle();
    await page.screenshot({ path: join(outDir, `real-${name}-dark.png`) });
    await page.emulateMedia({ colorScheme: 'light' });
    await page.waitForTimeout(200);
  };
  const since = (mark, method, re) => requests.slice(mark).filter((r) => r.method === method && re.test(r.path));
  const step = async (name, fn) => {
    try {
      const detail = await fn();
      record(name, true, detail ?? '');
    } catch (e) {
      record(name, false, String(e?.message ?? e).split('\n')[0]);
      await page.screenshot({ path: join(outDir, `real-FAILED-${results.length}.png`) }).catch(() => {});
    }
  };
  // Direct API access with the browser's cookie, to check what the server stored.
  const apiGet = async (path) => {
    const res = await context.request.get(`${BASE}/api/v1${path}`);
    if (!res.ok()) throw new Error(`GET ${path} -> ${res.status()}`);
    return res.json();
  };
  const apiPatch = async (id, body) => {
    // "Another tab": a cookie request needs the Origin header.
    const res = await context.request.patch(`${BASE}/api/v1/items/${id}`, { data: body, headers: { origin: BASE } });
    if (!res.ok()) throw new Error(`PATCH ${id} -> ${res.status()}`);
    return res.json();
  };
  const apiPost = async (path, body) => {
    const res = await context.request.post(`${BASE}/api/v1${path}`, { data: body, headers: { origin: BASE } });
    if (!res.ok()) throw new Error(`POST ${path} -> ${res.status()}`);
    return res.json();
  };
  const getItem = async (id) => (await apiGet(`/items/${id}`)).item;
  const getDetail = (id) => apiGet(`/items/${id}`);
  const lite = async (kind) => (await apiGet(`/items?kind=${kind}&lite=true`)).items;
  const byTitle = (list, title) => {
    const hit = list.find((i) => i.title === title);
    if (!hit) throw new Error(`sample item "${title}" not found - run against a fresh seed-demo`);
    return hit;
  };
  const ms = (iso) => Date.parse(iso);
  /** Lines only in `a` (removed) and only in `b` (added), by longest common subsequence. */
  const lineDiff = (a, b) => {
    const x = a.split('\n');
    const y = b.split('\n');
    const lcs = Array.from({ length: x.length + 1 }, () => new Uint16Array(y.length + 1));
    for (let i = x.length - 1; i >= 0; i--) for (let j = y.length - 1; j >= 0; j--) lcs[i][j] = x[i] === y[j] ? lcs[i + 1][j + 1] + 1 : Math.max(lcs[i + 1][j], lcs[i][j + 1]);
    const removed = [];
    const added = [];
    let i = 0;
    let j = 0;
    while (i < x.length && j < y.length) {
      if (x[i] === y[j]) {
        i++;
        j++;
      } else if (lcs[i + 1][j] >= lcs[i][j + 1]) removed.push(x[i++]);
      else added.push(y[j++]);
    }
    removed.push(...x.slice(i));
    added.push(...y.slice(j));
    return { removed, added };
  };
  const closePanel = async () => {
    if (await page.locator('aside.panel').count()) await page.getByRole('button', { name: '속성 닫기' }).click();
    await page.locator('aside.panel').waitFor({ state: 'detached' });
  };
  const addDays = (dateStr, n) => {
    const [y, m, d] = dateStr.split('-').map(Number);
    return new Date(Date.UTC(y, m - 1, d + n)).toISOString().slice(0, 10);
  };
  let TZ = 'Asia/Seoul';
  /** Value for <input type="datetime-local"> showing the instant in the owner's zone. */
  const localInput = (iso) => {
    const parts = Object.fromEntries(
      new Intl.DateTimeFormat('en-CA', {
        timeZone: TZ, hourCycle: 'h23', year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit',
      }).formatToParts(new Date(iso)).map((p) => [p.type, p.value]),
    );
    return `${parts.year}-${parts.month}-${parts.day}T${parts.hour}:${parts.minute}`;
  };
  const drag = async (from, to, steps = 8) => {
    await page.mouse.move(from.x, from.y);
    await page.mouse.down();
    await page.mouse.move(from.x + (to.x - from.x) * 0.25, from.y + (to.y - from.y) * 0.25, { steps: 3 });
    await page.mouse.move(to.x, to.y, { steps });
    await page.waitForTimeout(80);
    await page.mouse.up();
  };

  // =====================================================================================
  // login
  // =====================================================================================
  await step('static: deep links serve the app, unknown API paths answer JSON 404', async () => {
    for (const p of ['/', '/journal/2026-12-09', '/gantt', '/pages/01ARZ3NDEKTSV4RRFFQ69G5FAV', '/timetable', '/search']) {
      const res = await context.request.get(BASE + p);
      const text = await res.text();
      assert(res.status() === 200 && /<div id="app"|<body/.test(text) && /text\/html/.test(res.headers()['content-type'] ?? ''), `${p} did not serve index.html`);
    }
    const nope = await context.request.get(`${BASE}/api/nope`);
    assert(nope.status() === 404 && (await nope.json()).error === 'not_found', '/api/nope is not a JSON 404');
    const asset = await context.request.get(`${BASE}/assets/nope.js`);
    assert(asset.status() === 404, 'a missing asset should be 404');
  });

  await step('login: no session redirects to /login', async () => {
    await expecting([[401, /\/api\/v1\/me$/]], async () => {
      await page.goto(`${BASE}/journal`);
      await page.waitForURL('**/login**');
      await page.getByLabel('아이디').waitFor();
    });
  });
  await step('login: wrong password shows an error', async () => {
    await expecting([[401, /\/auth\/login$/]], async () => {
      await page.getByLabel('아이디').fill(USER);
      await page.getByLabel('비밀번호').fill(`${PASSWORD}-wrong`);
      await page.getByRole('button', { name: '로그인' }).click();
      await page.getByRole('alert').filter({ hasText: '맞지 않습니다' }).waitFor();
    });
    await shot('login');
  });
  await step('login: right password lands on the journal', async () => {
    await page.getByLabel('아이디').fill(USER);
    await page.getByLabel('비밀번호').fill(PASSWORD);
    await page.getByRole('button', { name: '로그인' }).click();
    await page.waitForURL(/\/journal/);
    await page.locator('article.card').first().waitFor();
  });

  const me = await apiGet('/me');
  TZ = me.tz;
  const T = me.today;
  const entriesAll = await lite('entry');
  const tasksAll = await lite('task');
  if (!tasksAll.some((t) => t.title === '웹 화면 붙이기')) {
    throw new Error('sample data not found: run `worktrail seed-demo` on a fresh data directory first');
  }
  console.log(`    server today ${T}, zone ${TZ}, ${entriesAll.length} entries, ${tasksAll.length} tasks`);

  // =====================================================================================
  // journal
  // =====================================================================================
  if (wants('journal')) {
    const todays = entriesAll.filter((e) => e.local_date === T && e.status !== 'trivial');
    const auto = todays.find((e) => e.source === 'claude_code' && e.locked_fields.length === 0 && e.status === 'final') ?? todays[0];
    const autoCard = page.locator(`[id="entry-${auto.id}"]`);
    const before = await getItem(auto.id);
    const typed = '통합 점검에서 직접 덧붙인 줄';
    const openCard = async (card) => {
      if ((await card.locator('.head').getAttribute('aria-expanded')) !== 'true') await card.locator('.head').click();
      await card.locator('.detail').waitFor();
    };

    await step('journal: today is a list of compact cards, with a month strip and a day note', async () => {
      await page.goto(`${BASE}/journal`);
      await page.evaluate(() => localStorage.removeItem('worktrail.journal.expandAll'));
      await page.reload();
      await page.locator('article.card .head').first().waitFor();
      await page.locator('.daynote-read li').first().waitFor();
      const cards = await page.locator('article.card').count();
      const strip = await page.locator('nav.strip ol li').count();
      const note = await page.locator('.daynote-read').innerText();
      // Reading a day needs neither editor: their chunks are fetched when something is edited.
      await page.waitForTimeout(300);
      const editorChunks = await page.evaluate(() => performance.getEntriesByType('resource').map((r) => r.name).filter((n) => /\/(WysiwygEditor|CodeEditor)-[^/]*\.js$/.test(n)));
      assert(editorChunks.length === 0, `editor code loaded just to read the journal: ${editorChunks}`);
      assert(cards === todays.length, `expected ${todays.length} cards, saw ${cards}`);
      assert(strip >= 28, `month strip has ${strip} cells`);
      assert(note.trim().length > 0, 'the seeded day note is not shown');
      assert((await page.locator('article.card.open').count()) === 0, 'cards are not collapsed by default');
      const rows = await page.locator('article.card').evaluateAll((els) =>
        els.map((el) => ({
          h: Math.round(el.getBoundingClientRect().height),
          time: el.querySelector('.head .time')?.textContent.trim() ?? '',
          title: el.querySelector('.head .title')?.textContent.trim() ?? '',
          line: el.querySelector('.oneline .line')?.textContent.trim() ?? '',
          badges: el.querySelectorAll('.head .badge').length,
        })),
      );
      for (const r of rows) {
        assert(r.h <= 96, `a collapsed card is ${r.h}px tall`);
        assert(/\d{2}:\d{2}/.test(r.time) && r.title && r.badges >= 1, `collapsed card misses time, title or badge: ${JSON.stringify(r)}`);
        assert(r.line !== r.title, `the summary line repeats the title: ${r.title}`);
      }
      await shot('journal');
      await shot('journal-compact');
      return `${cards} cards, heights ${rows.map((r) => r.h).join('/')}px, ${strip} day cells`;
    });

    await step('journal: a card opens by keyboard; "모두 펼치기" opens all and is remembered', async () => {
      const head = autoCard.locator('.head');
      await head.focus();
      await page.keyboard.press('Enter');
      await autoCard.locator('.md h2').first().waitFor();
      assert((await head.getAttribute('aria-expanded')) === 'true', 'aria-expanded is not true after Enter');
      await page.keyboard.press('Space');
      await autoCard.locator('.detail').waitFor({ state: 'detached' });
      await page.getByRole('button', { name: '모두 펼치기' }).click();
      const n = await page.locator('article.card').count();
      assert((await page.locator('article.card.open').count()) === n, 'not every card opened');
      await page.reload();
      await page.locator('article.card.open .md').first().waitFor();
      assert((await page.locator('article.card.open').count()) === n, 'the choice was not remembered after a reload');
      // An open card does not print the title a second time as its summary.
      const repeated = await page.locator('article.card.open').evaluateAll((els) =>
        els.filter((el) => {
          const title = el.querySelector('.head .title')?.textContent.trim();
          const first = el.querySelector('.body .md > h2:first-child + p');
          return el.querySelector('.body .md > h2:first-child')?.textContent.trim() === '요약' && first?.textContent.trim() === title;
        }).length,
      );
      assert(repeated === 0, `${repeated} open cards repeat the title as the summary`);
      await shot('journal-expanded');
      await page.getByRole('button', { name: '모두 접기' }).click();
      assert((await page.locator('article.card.open').count()) === 0, 'cards did not collapse again');
      assert((await page.evaluate(() => localStorage.getItem('worktrail.journal.expandAll'))) === '0', 'collapsed state not stored');
      return `${n} cards opened and collapsed`;
    });

    await step('journal: facts panel opens', async () => {
      await openCard(autoCard);
      await autoCard.locator('summary').click();
      await autoCard.locator('.facts').waitFor();
      const lines = await autoCard.locator('.facts .line').count();
      await autoCard.scrollIntoViewIfNeeded();
      await shot('journal-facts');
      await autoCard.locator('summary').click();
      assert(lines > 0, 'no fact lines');
      return `${lines} fact lines`;
    });

    await step('journal: opening the editor and saving without typing sends nothing and locks nothing', async () => {
      const mark = requests.length;
      await openCard(autoCard);
      await autoCard.getByRole('button', { name: '편집' }).click();
      await autoCard.locator('.ws-prose').waitFor();
      await autoCard.locator('.ws-prose').click();
      await page.waitForTimeout(600);
      await autoCard.getByRole('button', { name: '저장', exact: true }).click();
      await autoCard.locator('.ws-prose').waitFor({ state: 'detached' });
      // once more, switching through the three modes before saving
      await autoCard.getByRole('button', { name: '편집' }).click();
      await autoCard.locator('.ws-prose').waitFor();
      await autoCard.getByRole('button', { name: '원문', exact: true }).click();
      await autoCard.locator('.cm-content').waitFor();
      await autoCard.getByRole('button', { name: '기본 입력창' }).click();
      assert((await autoCard.locator('textarea.plain').inputValue()) === before.body_md, 'the textarea does not hold the stored body exactly');
      await autoCard.getByRole('button', { name: '바로 보기' }).click();
      await autoCard.locator('.ws-prose').waitFor();
      await page.keyboard.press('Control+Enter');
      await autoCard.locator('.ws-prose').waitFor({ state: 'detached' });
      const writes = requests.slice(mark).filter((r) => r.method !== 'GET');
      assert(writes.length === 0, `unexpected writes: ${writes.map((r) => `${r.method} ${r.path}`)}`);
      const after = await getItem(auto.id);
      assert(after.body_md === before.body_md && after.updated_at === before.updated_at, 'the entry changed on the server');
      assert(after.locked_fields.length === 0, `locked_fields = ${JSON.stringify(after.locked_fields)}`);
      return '0 writes, body and locked_fields untouched';
    });

    await step('journal: edit a body in the WYSIWYG editor, save with If-Match, body_md gets locked', async () => {
      const mark = requests.length;
      await autoCard.scrollIntoViewIfNeeded();
      await autoCard.getByRole('button', { name: '편집' }).click();
      await autoCard.locator('.ws-prose').waitFor();
      assert((await autoCard.locator('.ws-prose h2').count()) >= 3, 'the section headings are not rendered as headings in the editor');
      await autoCard.locator('.ws-prose').click();
      await page.keyboard.press('Control+End');
      // the body ends with the "남은 일" list: Enter continues it
      await page.keyboard.press('Enter');
      await page.keyboard.type(typed);
      await shot('journal-edit');
      await autoCard.getByRole('button', { name: '저장', exact: true }).click();
      await autoCard.locator('.ws-prose').waitFor({ state: 'detached' });
      const patches = since(mark, 'PATCH', /\/items\//);
      assert(patches.length === 1, `expected 1 PATCH, saw ${patches.length}`);
      assert(patches[0].headers['if-match'], 'PATCH had no If-Match');
      const after = await getItem(auto.id);
      const d = lineDiff(before.body_md, after.body_md);
      assert(d.removed.length === 0 && d.added.length === 1 && d.added[0] === `- ${typed}`, `diff is not one added list line: ${JSON.stringify(d)}`);
      assert(JSON.stringify(after.locked_fields) === '["body_md"]', `locked_fields = ${JSON.stringify(after.locked_fields)}`);
      await autoCard.getByText('직접 수정').waitFor();
      return `diff: +1 line, locked_fields ${JSON.stringify(after.locked_fields)}`;
    });

    await step('journal: properties panel changes end time, tags, project and linked task; each field locks', async () => {
      const mark = requests.length;
      await openCard(autoCard);
      const trigger = autoCard.getByRole('button', { name: '속성' });
      await trigger.focus();
      await page.keyboard.press('Enter');
      const panel = page.locator('aside.panel');
      await panel.getByLabel('제목').waitFor();
      assert(await page.evaluate(() => !!document.activeElement?.closest('aside.panel')), 'focus did not move into the panel');
      // end time +10 minutes; start is left alone and must not be locked
      const newEnd = new Date(ms(before.end_at) + 10 * 60000);
      newEnd.setUTCSeconds(0, 0);
      const timeMark = requests.length;
      await panel.locator('#prop-end').fill(localInput(newEnd.toISOString()));
      await page.waitForTimeout(300);
      assert(since(timeMark, 'PATCH', /\/items\//).length === 0, 'the time was saved before the field was left');
      await panel.locator('#prop-end').blur();
      await panel.getByText(/저장됨/).waitFor();
      const timePatches = since(timeMark, 'PATCH', /\/items\//);
      assert(timePatches.length === 1 && !/"end_at":null/.test(timePatches[0].body ?? ''), `time edit sent ${timePatches.map((p) => p.body)}`);
      let now = await getItem(auto.id);
      assert(ms(now.end_at) === newEnd.getTime(), `end_at is ${now.end_at}, wanted ${newEnd.toISOString()}`);
      assert(ms(now.start_at) === ms(before.start_at), 'start_at moved');
      assert(now.locked_fields.includes('end_at') && !now.locked_fields.includes('start_at'), `after end edit: ${JSON.stringify(now.locked_fields)}`);
      // tag
      await panel.locator('#prop-tags').fill('통합점검');
      await page.keyboard.press('Enter');
      await panel.locator('.chip.tag', { hasText: '통합점검' }).waitFor();
      // project
      await panel.getByLabel('프로젝트').fill('workspace-통합');
      await page.keyboard.press('Enter');
      await page.waitForTimeout(300);
      // linked task (the seed links this entry to another task; the panel replaces the link)
      const target = byTitle(tasksAll, '한국어 검색');
      await panel.getByLabel('연결 태스크').selectOption(target.id);
      await page.waitForTimeout(400);
      await shot('journal-properties');
      const detail = await getDetail(auto.id);
      now = detail.item;
      assert(now.tags.includes('통합점검'), 'tag was not saved');
      assert(now.project === 'workspace-통합', `project is ${now.project}`);
      const want = ['body_md', 'end_at', 'project', 'tags'];
      assert(JSON.stringify([...now.locked_fields].sort()) === JSON.stringify(want), `locked_fields = ${JSON.stringify(now.locked_fields)}`);
      const logs = detail.links_out.filter((l) => l.rel === 'logs');
      assert(logs.length === 1 && logs[0].dst === target.id, `logs links: ${JSON.stringify(logs)}`);
      assert(since(mark, 'PUT', /\/links$/).length === 1, 'no PUT /links');
      // Esc closes the panel and focus goes back to the button that opened it
      await panel.focus();
      await page.keyboard.press('Escape');
      await panel.waitFor({ state: 'detached' });
      assert(await trigger.evaluate((el) => el === document.activeElement), 'focus did not return to the 속성 button');
      await autoCard.locator('.chip.project', { hasText: 'workspace-통합' }).waitFor();
      return `1 PATCH for the time edit, focus in and back, locked_fields ${JSON.stringify(now.locked_fields)}`;
    });

    await step('journal: revision history lists the edits and restores the first state', async () => {
      await openCard(autoCard);
      await autoCard.getByRole('button', { name: '이력' }).click();
      const rows = page.locator('dialog .list button');
      await rows.first().waitFor();
      const n = await rows.count();
      assert(n >= 4, `expected at least 4 revisions, saw ${n}`);
      await shot('journal-revisions');
      await rows.last().click(); // the oldest snapshot = the entry before any of the edits above
      await page.getByRole('button', { name: '이 상태로 복원' }).click();
      await page.locator('dialog.dialog').waitFor({ state: 'detached' });
      const after = await getItem(auto.id);
      assert(after.body_md === before.body_md, 'body was not restored byte for byte');
      assert(after.project === before.project, `project is ${after.project}`);
      assert(!after.tags.includes('통합점검'), 'tags were not restored');
      assert(ms(after.end_at) === ms(before.end_at), 'end_at was not restored');
      const revs = (await apiGet(`/items/${auto.id}/revisions`)).revisions;
      assert(revs.length === n + 1, `restore did not add a revision (${revs.length} vs ${n})`);
      return `${n} revisions, restored; locked_fields now ${JSON.stringify(after.locked_fields)}`;
    });

    await step('journal: hand the edited fields back to automatic updates', async () => {
      await openCard(autoCard);
      await autoCard.getByRole('button', { name: '속성' }).click();
      const panel = page.locator('aside.panel');
      await panel.getByRole('button', { name: '자동 갱신에 다시 맡기기' }).click();
      await panel.getByText(/저장됨/).waitFor();
      const after = await getItem(auto.id);
      assert(after.locked_fields.length === 0, `locked_fields = ${JSON.stringify(after.locked_fields)}`);
      await closePanel();
      await autoCard.getByText('자동 생성').waitFor();
    });

    await step('journal: a pending narrative can be read, kept (cancelled dismiss) and merged', async () => {
      const pending = entriesAll.find((e) => e.pending_md);
      assert(pending, 'the seed has no entry with pending_md');
      const mark = requests.length;
      await page.goto(`${BASE}/journal/${pending.local_date}?item=${pending.id}`);
      const card = page.locator(`[id="entry-${pending.id}"]`);
      // the card named in the address is open although the others are collapsed
      await card.locator('.pending').waitFor();
      await card.getByRole('button', { name: '내용 보기' }).click();
      await card.scrollIntoViewIfNeeded();
      await shot('journal-pending');
      dialogAnswer = false;
      await card.getByRole('button', { name: '버리기' }).click();
      await page.waitForTimeout(200);
      assert(since(mark, 'PATCH', /\/items\//).length === 0, 'a cancelled dismiss still sent a PATCH');
      await card.getByRole('button', { name: '합치기' }).click();
      await card.locator('.pending').waitFor({ state: 'detached' });
      assert(since(mark, 'POST', /merge-pending$/).length === 1, 'no merge-pending request');
      const after = await getItem(pending.id);
      assert(after.pending_md === null && after.body_md.includes('\n---\n'), 'server did not merge');
      return `body is now ${after.body_md.length} chars, pending_md cleared`;
    });

    await step('journal: trivial sessions are hidden until asked for', async () => {
      const days = (await apiGet(`/journal?from=${addDays(T, -14)}&to=${T}`)).days;
      const day = days.find((d) => d.trivial_count > 0);
      assert(day, 'the seed has no trivial session');
      await page.goto(`${BASE}/journal/${day.date}`);
      await page.locator('article.card').first().waitFor();
      const hidden = await page.locator('article.card').count();
      await page.getByRole('button', { name: new RegExp(`사소한 세션 ${day.trivial_count}개 보기`) }).click();
      const shown = await page.locator('article.card').count();
      assert(hidden === day.entry_count - day.trivial_count && shown === day.entry_count, `cards ${hidden} -> ${shown}, day has ${day.entry_count}`);
      return `${day.date}: ${hidden} -> ${shown} cards`;
    });

    await step('journal: "직접 작성" and N create nothing until the first save; cancelling leaves no card', async () => {
      const mark = requests.length;
      await page.goto(`${BASE}/journal`);
      await page.locator('article.card').first().waitFor();
      const cardsBefore = await page.locator('article.card').count();
      const entriesBefore = (await lite('entry')).length;
      await page.getByRole('button', { name: '직접 작성' }).first().click();
      await page.locator('article.card.new .title-input').waitFor();
      await page.locator('article.card.new').getByRole('button', { name: '취소' }).click();
      await page.locator('article.card.new').waitFor({ state: 'detached' });
      // the N shortcut, then Esc in the title field
      await page.locator('h1.view-title').click();
      await page.keyboard.press('n');
      await page.locator('article.card.new .title-input').waitFor();
      assert((await page.locator('article.card.new .title-input').inputValue()) === '', 'the shortcut key was typed into the title');
      await page.keyboard.press('Escape');
      await page.locator('article.card.new').waitFor({ state: 'detached' });
      // saving an empty card is the same as cancelling
      await page.keyboard.press('n');
      await page.locator('article.card.new .ws-prose').waitFor();
      await page.locator('article.card.new').getByRole('button', { name: '저장', exact: true }).click();
      await page.locator('article.card.new').waitFor({ state: 'detached' });
      const writes = requests.slice(mark).filter((r) => r.method !== 'GET');
      assert(writes.length === 0, `writes without a save: ${writes.map((r) => `${r.method} ${r.path}`)}`);
      assert((await page.locator('article.card').count()) === cardsBefore, 'a card was left behind');
      assert((await lite('entry')).length === entriesBefore, 'the server has a new entry');
      return '3 cancelled drafts, 0 requests, 0 cards left';
    });

    await step('journal: write a manual entry with Markdown shortcuts, delete it and undo', async () => {
      const mark = requests.length;
      await page.getByRole('button', { name: '직접 작성' }).first().click();
      const card = page.locator('article.card.new');
      await card.locator('.title-input').fill('통합 점검 메모');
      await card.locator('.ws-prose').click();
      await page.keyboard.type('## 요약');
      await page.keyboard.press('Enter');
      await page.keyboard.type('손으로 쓴 칸입니다. **굵게**, `코드`.');
      await card.locator('.ws-prose h2', { hasText: '요약' }).waitFor();
      await card.locator('.ws-prose strong', { hasText: '굵게' }).waitFor();
      await card.locator('.ws-prose code', { hasText: '코드' }).waitFor();
      assert(since(mark, 'POST', /\/items$/).length === 0, 'the entry was created before it was saved');
      await card.getByRole('button', { name: '저장', exact: true }).click();
      await page.locator('article.card .title', { hasText: '통합 점검 메모' }).waitFor();
      const posts = since(mark, 'POST', /\/items$/);
      assert(posts.length === 1 && since(mark, 'PATCH', /\/items\//).length === 0, `expected exactly 1 POST and no PATCH, saw ${posts.length} POST`);
      const created = (await lite('entry')).find((e) => e.title === '통합 점검 메모');
      assert(created && created.source === 'manual' && created.local_date === T, 'manual entry not stored as expected');
      const full = await getItem(created.id);
      assert(full.body_md === '## 요약\n\n손으로 쓴 칸입니다. **굵게**, `코드`.\n', `stored body: ${JSON.stringify(full.body_md)}`);
      assert(full.locked_fields.length === 0, 'fields locked on a manual entry');
      const mine = page.locator(`[id="entry-${created.id}"]`);
      await mine.getByText('직접 작성').waitFor();
      // the new card is open; delete from the properties panel, then undo from the toast
      await mine.getByRole('button', { name: '속성' }).click();
      const panel = page.locator('aside.panel');
      await panel.getByRole('button', { name: '삭제' }).click();
      await panel.getByRole('button', { name: '삭제', exact: true }).click();
      await mine.waitFor({ state: 'detached' });
      assert((await getItem(created.id)).deleted_at !== null, 'entry was not moved to the trash');
      await page.getByRole('button', { name: '되돌리기' }).click();
      await mine.waitFor();
      assert((await getItem(created.id)).deleted_at === null, 'undo did not restore the entry');
      return '1 POST on save, DELETE, restore';
    });

    await step('journal: day note is created (POST kind=day) and then patched; focus alone saves nothing', async () => {
      const day = addDays(T, -2);
      const mark = requests.length;
      await page.goto(`${BASE}/journal/${day}`);
      const note = page.locator('.daynote .ws-prose');
      const read = page.locator('.daynote-read');
      await read.waitFor();
      assert((await read.locator('.md').count()) === 0, 'expected no day note on this day');
      await read.click(); // the text turns into the editor, with the caret in it
      await note.waitFor();
      assert(await note.evaluate((el) => el === document.activeElement), 'the day note editor did not take focus');
      await page.locator('h1.view-title').click();
      await page.waitForTimeout(300);
      assert(requests.slice(mark).filter((r) => r.method !== 'GET').length === 0, 'focusing the empty day note wrote something');
      await note.click();
      await page.keyboard.type('- 통합 점검: 이 날의 메모');
      await note.locator('ul li').waitFor();
      await page.locator('h1.view-title').click();
      await page.waitForTimeout(400);
      const posts = since(mark, 'POST', /\/items$/);
      assert(posts.length === 1 && /"kind":"day"/.test(posts[0].body ?? ''), 'no POST of kind day');
      await note.click();
      await page.keyboard.press('Control+End');
      await page.keyboard.type(' (고침)');
      await page.locator('h1.view-title').click();
      await page.waitForTimeout(400);
      const patches = since(mark, 'PATCH', /\/items\//);
      assert(patches.length === 1 && patches[0].headers['if-match'], 'second save was not a PATCH with If-Match');
      const j = await apiGet(`/journal/${day}`);
      assert(j.day?.body_md === '- 통합 점검: 이 날의 메모 (고침)\n', `day note on the server: ${JSON.stringify(j.day?.body_md)}`);
      // the seeded note of today: focus in and out must not save
      const mark2 = requests.length;
      await page.goto(`${BASE}/journal`);
      // clicking a word puts the caret at that word: typing lands there, and undo leaves the note as it was
      const word = page.locator('.daynote-read li', { hasText: '주간 회의' });
      const box = await word.boundingBox();
      await page.mouse.click(box.x + box.width - 2, box.y + box.height / 2);
      await page.locator('.daynote .ws-prose li').first().waitFor();
      await page.keyboard.type('!');
      assert((await page.locator('.daynote .ws-prose li', { hasText: '주간 회의!' }).count()) === 1, 'the caret was not placed where the note was clicked');
      await page.keyboard.press('Control+z');
      await page.locator('h1.view-title').click();
      await page.waitForTimeout(400);
      assert(requests.slice(mark2).filter((r) => r.method !== 'GET').length === 0, 'focusing the seeded day note wrote something');
    });

    await step('journal: empty day and day navigation', async () => {
      await page.goto(`${BASE}/journal/2020-01-01`);
      await page.getByText('이 날의 일지가 비어 있습니다').waitFor();
      await shot('journal-empty');
      await page.goto(`${BASE}/journal`);
      await page.locator('article.card').first().waitFor();
      const j = await apiGet(`/journal/${T}`);
      await page.getByRole('button', { name: '기록이 있는 이전 날' }).click();
      await page.waitForURL(new RegExp(`/journal/${j.prev_date}$`));
      await page.locator('article.card').first().waitFor();
      await page.keyboard.press('ArrowRight');
      await page.waitForURL(/\/journal$/);
    });
  }

  // =====================================================================================
  // pages
  // =====================================================================================
  if (wants('pages')) {
    const pagesAll = await lite('page');
    const root = byTitle(pagesAll, 'workspace 시작하기 (샘플)');
    const notes = byTitle(pagesAll, '프로젝트 노트 (샘플)');
    const minutes = byTitle(pagesAll, '주간 회의록 (샘플)');
    const design = byTitle(pagesAll, 'workspace 설계 메모 (샘플)');
    const treeRow = (title) => page.locator('.tree li.node', { has: page.locator(`a[title="${title}"]`) });
    const prose = page.locator('.doc-editor .ws-prose');
    const modeButton = (name) => page.locator('.doc-editor .bar').getByRole('button', { name, exact: true });
    const saved = () => page.locator('.save.saved').waitFor({ timeout: 6000 });

    await step('pages: the tree comes from the light list and shows its first level; the body is fetched when a page opens', async () => {
      const mark = requests.length;
      await page.goto(`${BASE}/pages`);
      await page.evaluate(() => {
        for (const k of Object.keys(localStorage)) if (k.startsWith('worktrail.pages.') || k.startsWith('worktrail.editor')) localStorage.removeItem(k);
      });
      await page.reload();
      await page.getByText('문서를 고르세요').waitFor();
      const lists = since(mark, 'GET', /\/items\?/);
      assert(lists.length >= 1 && lists.every((r) => /lite=true/.test(r.path) && /kind=page/.test(r.path)), `list request: ${lists.map((r) => r.path)}`);
      const firstRows = await page.locator('.tree li.node').count();
      assert(firstRows >= 4, `the tree shows ${firstRows} rows on a first visit (expected the first level open)`);
      const mark2 = requests.length;
      await page.locator('.tree a', { hasText: 'workspace 시작하기 (샘플)' }).click();
      await prose.locator('h1').waitFor();
      assert(since(mark2, 'GET', new RegExp(`/items/${root.id}$`)).length === 1, 'the open page was not fetched by id');
      assert((await page.locator('.doc-editor .preview').count()) === 0, 'a separate preview pane is still shown');
      // open the tree one more level so the screenshot shows nesting
      await treeRow(notes.title).locator('button.twisty').click();
      await treeRow(design.title).waitFor();
      const missing = await prose.locator('a.wikilink.missing').count();
      assert(missing === 0, `${missing} wiki links flagged as missing although the pages exist`);
      assert((await prose.locator('a.wikilink').count()) === 2 && (await prose.locator('pre').count()) === 1, 'wiki links or the code block are not rendered in the editor');
      await shot('pages');
      return `${firstRows} tree rows on first visit`;
    });

    await step('pages: opening every sample page without typing sends no PATCH and changes no body', async () => {
      const mark = requests.length;
      const bodies = new Map();
      for (const p of pagesAll) bodies.set(p.id, (await getItem(p.id)));
      for (const p of pagesAll) {
        await page.goto(`${BASE}/pages/${p.id}`);
        await prose.waitFor();
        await prose.click();
        await page.keyboard.press('Control+End');
        await page.waitForTimeout(1300); // longer than the autosave delay
        assert((await page.locator('.save').innerText()).includes('저장됨'), `${p.title}: save state is "${await page.locator('.save').innerText()}"`);
      }
      const writes = requests.slice(mark).filter((r) => r.method !== 'GET');
      assert(writes.length === 0, `writes: ${writes.map((r) => `${r.method} ${r.path}`)}`);
      for (const p of pagesAll) {
        const now = await getItem(p.id);
        assert(now.body_md === bodies.get(p.id).body_md && now.updated_at === bodies.get(p.id).updated_at, `${p.title} changed on the server`);
      }
      return `${pagesAll.length} pages opened and clicked, 0 writes`;
    });

    await step('pages: 바로 보기 / 원문 / 기본 입력창 show the same text and switching saves nothing', async () => {
      const mark = requests.length;
      const stored = (await getItem(design.id)).body_md;
      await page.goto(`${BASE}/pages/${design.id}`);
      await prose.locator('table').waitFor();
      assert((await prose.locator('table tr').count()) === 3 && (await prose.locator('input[type="checkbox"]').count()) === 2, 'table rows or task boxes missing in 바로 보기');
      await modeButton('원문').click();
      await page.locator('.doc-editor .cm-content').waitFor();
      const cm = await page.locator('.doc-editor .cm-content').evaluate((el) => [...el.querySelectorAll('.cm-line')].map((l) => l.textContent).join('\n'));
      assert(cm === stored, '원문 (CodeMirror) does not show the stored Markdown exactly');
      await shot('pages-source');
      await modeButton('기본 입력창').click();
      const ta = await page.locator('.doc-editor textarea.plain').inputValue();
      assert(ta === stored, '기본 입력창 does not hold the stored Markdown exactly');
      await modeButton('바로 보기').click();
      await prose.locator('table').waitFor();
      await page.reload();
      await prose.locator('table').waitFor();
      await modeButton('원문').click();
      await page.locator('.doc-editor .cm-content').waitFor();
      await page.reload();
      await page.locator('.doc-editor .cm-content').waitFor(); // the choice is remembered
      await modeButton('바로 보기').click();
      await prose.locator('table').waitFor();
      await page.waitForTimeout(1200);
      const writes = requests.slice(mark).filter((r) => r.method !== 'GET');
      assert(writes.length === 0, `writes while switching modes: ${writes.map((r) => `${r.method} ${r.path}`)}`);
      assert((await getItem(design.id)).body_md === stored, 'the body changed on the server');
      return `${stored.length} chars identical in all three modes, 0 writes`;
    });

    await step('pages: editing one paragraph changes only that paragraph on the server', async () => {
      const beforeItem = await getItem(design.id);
      const mark = requests.length;
      const para = prose.locator('p', { hasText: '모든 것이' });
      await para.click();
      await page.keyboard.press('End');
      await page.keyboard.type(' 한 문단만 고친다.');
      await saved();
      const after = await getItem(design.id);
      const d = lineDiff(beforeItem.body_md, after.body_md);
      assert(d.removed.length === 1 && d.added.length === 1, `changed lines: ${JSON.stringify(d)}`);
      assert(d.removed[0].startsWith('모든 것이') && d.added[0] === `${d.removed[0]} 한 문단만 고친다.`, `unexpected diff: ${JSON.stringify(d)}`);
      assert(after.body_md.includes('[[한국어 검색 메모 (샘플)]]') && !after.body_md.includes('\\['), 'the wiki link did not survive unescaped');
      assert(after.body_md.includes('|---|---|---|') && after.body_md.includes('```sql\n-- 하루 일지'), 'the table or the code fence was rewritten');
      const patches = since(mark, 'PATCH', /\/items\//);
      assert(patches.length >= 1 && patches.every((p) => p.headers['if-match']), 'autosave PATCH missing or without If-Match');
      // put it back by undo: the body is byte for byte the old one again
      await page.keyboard.press('Control+z');
      await page.waitForTimeout(200);
      for (let i = 0; i < 20 && (await prose.locator('p', { hasText: '한 문단만' }).count()) > 0; i++) await page.keyboard.press('Control+z');
      await page.waitForTimeout(1300);
      await saved();
      const undone = await getItem(design.id);
      assert(undone.body_md === beforeItem.body_md, 'undo did not bring the stored body back byte for byte');
      return `diff limited to 1 line of ${beforeItem.body_md.split('\n').length}; undo restored the exact body`;
    });

    await step('pages: wiki link in the editor opens the linked page', async () => {
      await page.goto(`${BASE}/pages/${root.id}`);
      await prose.locator('a.wikilink', { hasText: '프로젝트 노트 (샘플)' }).click();
      await page.waitForURL(new RegExp(`/pages/${notes.id}`));
      await prose.locator('h1').waitFor();
      assert((await page.locator('input.title').inputValue()) === notes.title, 'wrong page opened');
    });

    let scratch = null;
    await step('pages: Markdown typed in 바로 보기 becomes formatted content and is stored as Markdown', async () => {
      await page.getByRole('button', { name: '새 문서' }).click();
      await page.waitForFunction(() => document.activeElement?.classList.contains('title'));
      await page.keyboard.type('서식 점검 문서');
      await saved();
      scratch = (await lite('page')).find((p) => p.title === '서식 점검 문서');
      assert(scratch, 'new page not on the server');
      await prose.click();
      const K = (k) => page.keyboard.press(k);
      const Ty = (t) => page.keyboard.type(t);
      await Ty('# 큰 제목'); await K('Enter');
      await Ty('- 항목 하나'); await K('Enter'); await Ty('항목 둘'); await K('Enter'); await K('Enter');
      await Ty('1. 첫째'); await K('Enter'); await Ty('둘째'); await K('Enter'); await K('Enter');
      await Ty('[ ] 할 일'); await K('Enter'); await K('Enter');
      await Ty('> 인용문'); await K('Enter'); await K('Enter');
      await Ty('```sh'); await K('Enter'); await Ty('echo hi'); await K('ArrowDown');
      await Ty('**굵게** 와 `코드` 그리고 [[프로젝트 노트 (샘플)]] 와 [[주간 회의록 (샘플)|회의록]] 끝');
      const count = (sel) => prose.locator(sel).count();
      const got = {
        h1: await count('h1'), ul: await count('ul'), li: await count('li'), ol: await count('ol'), task: await count('li[data-item-type="task"] input[type="checkbox"]'),
        quote: await count('blockquote'), pre: await count('pre[data-language="sh"]'), strong: await count('strong'), code: await count('p code'), wiki: await count('a.wikilink'),
      };
      const want = { h1: 1, ul: 2, li: 5, ol: 1, task: 1, quote: 1, pre: 1, strong: 1, code: 1, wiki: 2 };
      assert(JSON.stringify(got) === JSON.stringify(want), `rendered structure ${JSON.stringify(got)}`);
      assert((await prose.locator('a.wikilink').nth(1).innerText()) === '회의록', 'the [[제목|표시]] link does not show its label');
      assert((await prose.innerText()).includes('**') === false, 'Markdown marks are still visible as text');
      await saved();
      const body = (await getItem(scratch.id)).body_md;
      const expected = [
        '# 큰 제목', '', '- 항목 하나', '- 항목 둘', '', '1. 첫째', '2. 둘째', '', '- [ ] 할 일', '', '> 인용문', '', '```sh', 'echo hi', '```', '',
        '**굵게** 와 `코드` 그리고 [[프로젝트 노트 (샘플)]] 와 [[주간 회의록 (샘플)|회의록]] 끝', '',
      ].join('\n');
      assert(body === expected, `stored Markdown:\n${body}`);
      const detail = await getDetail(scratch.id);
      assert(detail.links_out.filter((l) => l.rel === 'mentions').length === 2, 'the two [[links]] were not stored as mentions links');
      // a table from the |2x2| shortcut; Tab moves through cells and adds a row at the end
      await K('Enter'); await Ty('|2x2| ');
      await Ty('가'); await K('Tab'); await Ty('나'); await K('Tab'); await Ty('다'); await K('Tab'); await Ty('라'); await K('Tab'); await Ty('마');
      assert((await prose.locator('table tr').count()) === 3, 'Tab in the last cell did not add a row');
      await saved();
      const withTable = (await getItem(scratch.id)).body_md;
      assert(withTable.startsWith(expected) && /\| 가 \| 나 \|\n\|[ :-]+\|[ :-]+\|\n\| 다 \| 라 \|\n\| 마 \|/.test(withTable), `table not stored as a Markdown table:\n${withTable.slice(expected.length)}`);
      // checking the task box is stored as [x]
      await prose.locator('li[data-item-type="task"] input[type="checkbox"]').click();
      await saved();
      assert((await getItem(scratch.id)).body_md.includes('- [x] 할 일'), 'the checked box was not stored');
      await shot('pages-shortcuts');
      return `structure ${JSON.stringify(got)}`;
    });

    await step('pages: Hangul composition at a line start, after a shortcut and inside a list keeps every character', async () => {
      assert(scratch, 'the scratch page of the previous step is missing');
      const cdp = await context.newCDPSession(page);
      // The IME replaces the composing text jamo by jamo and commits each syllable.
      const STEPS = { 한: ['ㅎ', '하', '한'], 글: ['ㄱ', '그', '글'], 제: ['ㅈ', '제'], 목: ['ㅁ', '모', '목'], 항: ['ㅎ', '하', '항'], 둘: ['ㄷ', '두', '둘'], 셋: ['ㅅ', '세', '셋'] };
      const compose = async (text) => {
        for (const ch of text) {
          for (const s of STEPS[ch] ?? [ch]) {
            await cdp.send('Input.imeSetComposition', { text: s, selectionStart: s.length, selectionEnd: s.length });
            await page.waitForTimeout(15);
          }
          await cdp.send('Input.insertText', { text: ch });
          await page.waitForTimeout(15);
        }
      };
      // start from an empty body
      await prose.click();
      await page.keyboard.press('Control+a');
      await page.keyboard.press('Delete');
      await compose('한글'); // at the very start of a line
      await page.keyboard.press('Enter');
      await page.keyboard.type('## ');
      await compose('제목'); // right after a Markdown shortcut
      await page.keyboard.press('Enter');
      await page.keyboard.type('- ');
      await compose('항목');
      await page.keyboard.press('Enter');
      await compose('둘'); // first thing in a fresh list item
      await page.keyboard.press('Enter');
      await compose('셋');
      await page.keyboard.press('Home');
      await compose('한'); // at the start of a line that has text
      await saved();
      const body = (await getItem(scratch.id)).body_md;
      assert(body === '한글\n\n## 제목\n\n- 항목\n- 둘\n- 한셋\n', `stored after composition: ${JSON.stringify(body)}`);
      await cdp.detach();
      return JSON.stringify(body);
    });

    await step('pages: pasting plain text and Markdown text', async () => {
      assert(scratch, 'the scratch page is missing');
      const paste = (text) =>
        prose.evaluate((el, t) => {
          const data = new DataTransfer();
          data.setData('text/plain', t);
          el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
        }, text);
      await prose.click();
      await page.keyboard.press('Control+a');
      await page.keyboard.press('Delete');
      await paste('그냥 붙여 넣은 글자');
      await page.keyboard.press('Enter');
      await paste('## 붙여 넣은 제목\n\n- 하나\n- **둘**\n\n[[프로젝트 노트 (샘플)]] 그리고 [위험](javascript:alert(1)) 과 ![그림](https://example.invalid/x.png)\n');
      await prose.locator('h2', { hasText: '붙여 넣은 제목' }).waitFor();
      assert((await prose.locator('li').count()) === 2 && (await prose.locator('li strong').count()) === 1 && (await prose.locator('a.wikilink').count()) === 1, 'pasted Markdown was not turned into structure');
      const href = await prose.locator('a', { hasText: '위험' }).getAttribute('href');
      assert(!href, `a javascript: link kept its href in the editor: ${href}`);
      assert((await prose.locator('img[src]').count()) === 0 && (await prose.locator('.img-chip').count()) === 1, 'a remote image was loaded in the editor');
      await saved();
      const body = (await getItem(scratch.id)).body_md;
      assert(body.startsWith('그냥 붙여 넣은 글자\n\n## 붙여 넣은 제목\n\n- 하나\n- **둘**\n\n[[프로젝트 노트 (샘플)]]'), `stored after paste: ${JSON.stringify(body)}`);
      return 'plain text kept, Markdown structured, javascript: href dropped, remote image not loaded';
    });

    await step('pages: typing autosaves with If-Match; a typed [[link]] is stored unescaped and as a mentions link', async () => {
      const mark = requests.length;
      await treeRow(minutes.title).locator('a').click();
      await page.waitForURL(new RegExp(`/pages/${minutes.id}`));
      await prose.locator('h1').waitFor();
      const beforeBody = (await getItem(minutes.id)).body_md;
      await prose.click();
      await page.keyboard.press('Control+End');
      await page.keyboard.press('Enter');
      await page.keyboard.press('Enter');
      await page.keyboard.type('한글 입력 점검: 자동 저장 [[workspace 설계 메모 (샘플)]]');
      await saved();
      const patches = since(mark, 'PATCH', /\/items\//);
      assert(patches.length >= 1 && patches.every((p) => p.headers['if-match']), 'autosave PATCH missing or without If-Match');
      const detail = await getDetail(minutes.id);
      const d = lineDiff(beforeBody, detail.item.body_md);
      assert(d.removed.length === 0 && d.added.filter((l) => l).join('|') === '한글 입력 점검: 자동 저장 [[workspace 설계 메모 (샘플)]]', `diff: ${JSON.stringify(d)}`);
      assert(detail.links_out.some((l) => l.rel === 'mentions' && l.dst === design.id), 'the [[link]] was not stored as a mentions link');
      assert((await prose.locator('a.wikilink', { hasText: 'workspace 설계 메모 (샘플)' }).count()) === 1, 'the typed [[link]] is not shown as a link');
      return `${patches.length} PATCH, mentions link stored`;
    });

    await step('pages: a change made elsewhere gives a conflict banner; overwrite resolves it', async () => {
      await apiPatch(minutes.id, { tags: ['샘플', '회의', '다른탭'] });
      await prose.click();
      await page.keyboard.press('Control+End');
      await expecting([[409, new RegExp(`/items/${minutes.id}$`)]], async () => {
        await page.keyboard.press('Enter');
        await page.keyboard.type('충돌 뒤에 쓴 줄');
        await page.locator('.conflict[role="alert"]').waitFor({ timeout: 6000 });
      });
      await shot('pages-conflict');
      await page.getByRole('button', { name: '내 내용으로 덮어쓰기' }).click();
      await saved();
      const after = await getItem(minutes.id);
      assert(after.body_md.includes('충돌 뒤에 쓴 줄'), 'overwrite did not save the text');
      assert(after.tags.includes('다른탭'), 'the other change (tags) was lost by the overwrite');
    });

    await step('pages: leaving a page in conflict keeps the draft and offers it back', async () => {
      const draft = '충돌 중에 쓰고 떠난 줄';
      await apiPatch(minutes.id, { tags: ['샘플', '회의', '다른탭', '또다른탭'] });
      await prose.click();
      await page.keyboard.press('Control+End');
      await expecting([[409, new RegExp(`/items/${minutes.id}$`)]], async () => {
        await page.keyboard.press('Enter');
        await page.keyboard.type(draft);
        await page.locator('.conflict[role="alert"]').waitFor({ timeout: 6000 });
      });
      await treeRow(notes.title).locator('a').click();
      await page.waitForURL(new RegExp(`/pages/${notes.id}`));
      await page.locator('.toast', { hasText: '보관' }).waitFor();
      assert(!(await getItem(minutes.id)).body_md.includes(draft), 'the draft reached the server although the save was in conflict');
      await treeRow(minutes.title).locator('a').click();
      await page.locator('.conflict.recovered').waitFor();
      await shot('pages-recovered');
      await page.getByRole('button', { name: '보관한 내용 되살리기' }).click();
      await prose.locator('p', { hasText: draft }).waitFor();
      await saved();
      const after = await getItem(minutes.id);
      assert(after.body_md.includes(draft) && after.tags.includes('또다른탭'), 'the recovered draft was not saved, or the other change was lost');
      assert((await page.evaluate((id) => localStorage.getItem(`worktrail.pages.draft.${id}`), minutes.id)) === null, 'the kept copy was not removed after the save');
      return 'toast on leaving, banner on return, draft restored and saved';
    });

    await step('pages: leaving a page while the server is unreachable keeps the draft too', async () => {
      const draft = '연결이 끊긴 동안 쓴 줄';
      const pattern = `**/api/v1/items/${minutes.id}`;
      await page.route(pattern, (route) => (route.request().method() === 'PATCH' ? route.abort() : route.continue()));
      tolerateFailed = new RegExp(`/items/${minutes.id}$`);
      try {
        await prose.click();
        await page.keyboard.press('Control+End');
        await page.keyboard.press('Enter');
        await page.keyboard.type(draft);
        await page.locator('.save.error').waitFor({ timeout: 6000 });
        await treeRow(notes.title).locator('a').click();
        await page.waitForURL(new RegExp(`/pages/${notes.id}`));
        await page.locator('.toast', { hasText: '보관' }).waitFor();
      } finally {
        await page.unroute(pattern);
        await sleep(200);
        tolerateFailed = null;
      }
      await treeRow(minutes.title).locator('a').click();
      await page.locator('.conflict.recovered').waitFor();
      await page.getByRole('button', { name: '보관한 내용 되살리기' }).click();
      await saved();
      assert((await getItem(minutes.id)).body_md.includes(draft), 'the draft written while offline was lost');
      return 'draft kept across the failed save and restored';
    });

    await step('pages: revision history restores an earlier body', async () => {
      await page.getByRole('button', { name: '이력' }).click();
      const rows = page.locator('dialog .list button');
      await rows.first().waitFor();
      const n = await rows.count();
      assert(n >= 2, `expected at least 2 revisions, saw ${n}`);
      await rows.last().click();
      await page.getByRole('button', { name: '이 상태로 복원' }).click();
      await page.locator('dialog.dialog').waitFor({ state: 'detached' });
      const after = await getItem(minutes.id);
      assert(!after.body_md.includes('한글 입력 점검'), 'body was not restored');
      await page.waitForTimeout(300);
      assert(!(await prose.innerText()).includes('한글 입력 점검'), 'editor still shows the newer text');
      await page.waitForTimeout(1300);
      assert((await getItem(minutes.id)).updated_at === after.updated_at, 'the restored body was saved again by the editor');
      return `${n} revisions`;
    });

    await step('pages: plain textarea mode saves too', async () => {
      await modeButton('기본 입력창').click();
      const ta = page.locator('textarea.plain');
      await ta.waitFor();
      await ta.press('Control+End');
      await ta.pressSequentially('\n기본 입력창에서 쓴 줄');
      await saved();
      assert((await getItem(minutes.id)).body_md.includes('기본 입력창에서 쓴 줄'), 'textarea text not saved');
      await shot('pages-textarea');
      await modeButton('바로 보기').click();
      await prose.waitFor();
    });

    let made = null;
    let child = null;
    await step('pages: create, title, nest under another page, rename in the tree', async () => {
      const mark = requests.length;
      await page.getByRole('button', { name: '새 문서' }).click();
      await page.waitForFunction(() => document.activeElement?.classList.contains('title'));
      await page.keyboard.type('통합 점검 문서');
      await saved();
      await page.locator('.tree a', { hasText: '통합 점검 문서' }).waitFor();
      assert(since(mark, 'POST', /\/items$/).length === 1, 'no POST /items');
      made = (await lite('page')).find((p) => p.title === '통합 점검 문서');
      assert(made, 'new page not on the server');
      await prose.click();
      await page.keyboard.type('본문 한 줄.');
      await saved();
      await page.getByLabel('상위 문서').selectOption(minutes.id);
      await page.waitForTimeout(400);
      assert((await getItem(made.id)).parent_id === minutes.id, 'parent_id was not saved');
      // rename from the tree row
      const row = treeRow('통합 점검 문서');
      await row.hover();
      await row.getByRole('button', { name: /이름 바꾸기/ }).click();
      await page.locator('input.rename').fill('통합 점검 문서 (이름 변경)');
      await page.keyboard.press('Enter');
      await treeRow('통합 점검 문서 (이름 변경)').waitFor();
      await saved();
      const now = await getItem(made.id);
      assert(now.title === '통합 점검 문서 (이름 변경)' && now.body_md === '본문 한 줄.\n', `title/body on the server: ${now.title} / ${JSON.stringify(now.body_md)}`);
    });

    await step('pages: add a sub-page, then move it by drag and drop', async () => {
      const row = treeRow('통합 점검 문서 (이름 변경)');
      await row.hover();
      await row.getByRole('button', { name: /하위 문서 추가/ }).click();
      await page.waitForFunction(() => document.activeElement?.classList.contains('title'));
      await page.keyboard.type('하위 점검 문서');
      await saved();
      child = (await lite('page')).find((p) => p.title === '하위 점검 문서');
      assert(child && child.parent_id === made.id, 'sub-page has the wrong parent');
      // drag it onto another page, then back
      await treeRow('하위 점검 문서').dragTo(treeRow(notes.title));
      await page.waitForTimeout(400);
      assert((await getItem(child.id)).parent_id === notes.id, 'drag and drop did not change parent_id');
      await treeRow('하위 점검 문서').dragTo(treeRow('통합 점검 문서 (이름 변경)'));
      await page.waitForTimeout(400);
      assert((await getItem(child.id)).parent_id === made.id, 'second drop did not change parent_id');
    });

    await step('pages: deleting a page with a sub-page asks, removes both, and undo restores both', async () => {
      const mark = requests.length;
      const row = treeRow('통합 점검 문서 (이름 변경)');
      await row.hover();
      dialogAnswer = true;
      await row.getByRole('button', { name: /삭제/ }).click();
      await page.getByText('하위 문서 1개를 삭제했습니다').waitFor();
      assert(since(mark, 'DELETE', /\/items\//).length === 1, 'no DELETE');
      assert((await page.locator('.tree a', { hasText: '점검 문서' }).count()) === 1, 'deleted pages are still in the tree');
      assert((await getItem(made.id)).deleted_at && (await getItem(child.id)).deleted_at, 'parent or child is not in the trash');
      await page.getByRole('button', { name: '되돌리기' }).click();
      await treeRow('통합 점검 문서 (이름 변경)').waitFor();
      await treeRow('하위 점검 문서').waitFor();
      assert(!(await getItem(made.id)).deleted_at && !(await getItem(child.id)).deleted_at, 'undo did not restore both');
    });

    await step('pages: a link to a page that does not exist offers to create it', async () => {
      await page.goto(`${BASE}/pages?title=${encodeURIComponent('백업 정책')}`);
      await page.getByText('‘백업 정책’ 문서가 아직 없습니다').waitFor();
    });
  }

  // =====================================================================================
  // timetable
  // =====================================================================================
  if (wants('timetable')) {
    const blocks = await lite('block');
    const meeting = byTitle(blocks, '주간 회의');
    const filter = byTitle(blocks, '주문 목록 기간 필터');
    const prep = byTitle(blocks, '웹 화면 연결 준비');
    const SLOT = 26; // px per 30 minutes (SLOT_HEIGHT in Timetable.svelte)
    /** Text rows that are cut off by their box: vertically (row sticks out) or the time horizontally. */
    const cutRows = () =>
      page.locator('.ec-event').evaluateAll((events) => {
        const bad = [];
        for (const ev of events) {
          const box = ev.getBoundingClientRect();
          for (const row of ev.querySelectorAll('.ev > .ev-time, .ev > .ev-line')) {
            const r = row.getBoundingClientRect();
            if (r.height === 0) continue;
            if (r.top < box.top - 1 || r.bottom > box.bottom + 1) bad.push(`${row.textContent.trim()} (row ${Math.round(r.height)}px in a ${Math.round(box.height)}px box)`);
            else if (row.classList.contains('ev-time') && row.scrollWidth > row.clientWidth + 1) bad.push(`${row.textContent.trim()} (time is ${row.scrollWidth}px wide, room for ${row.clientWidth}px)`);
          }
        }
        return bad;
      });
    const ev = (title) => page.locator('.ec-event.ws-plan', { hasText: title });

    await step('timetable: week grid shows planned blocks and actual session spans', async () => {
      // Anchored on the server's journal date: between midnight and the day boundary the calendar
      // date is already the next day, and the seeded blocks of "today" would be off the day view.
      await page.goto(`${BASE}/timetable?date=${T}`);
      await page.locator('.ec-event.ws-plan').first().waitFor();
      await page.getByRole('button', { name: '주', exact: true }).click();
      await page.waitForTimeout(500);
      const plan = await page.locator('.ec-event.ws-plan').count();
      const actual = await page.locator('.ec-event.ws-actual').count();
      assert(plan >= 5 && actual >= 3, `plan ${plan}, actual ${actual}`);
      // no time label is cut in half, also where a block shares its column with session spans
      const cut = await cutRows();
      assert(cut.length === 0, `cut text rows: ${cut.slice(0, 4).join(' | ')}`);
      // the first hour label below the header is whole
      const head = await page.locator('.ec-header').boundingBox();
      const tops = await page.locator('.ec-body .ec-sidebar time').evaluateAll((els) => els.map((e) => e.getBoundingClientRect().top));
      const firstVisible = tops.find((t) => t >= head.y + head.height - 6);
      assert(firstVisible >= head.y + head.height, `the first hour label starts ${Math.round(head.y + head.height - firstVisible)}px under the header`);
      // every recorded span is readable: at least one text line high and labelled
      const blank = await page.locator('.ec-event.ws-actual, .ec-event.ws-entry').evaluateAll((els) =>
        els
          .filter((e) => e.getBoundingClientRect().height < 12 || !(e.textContent ?? '').trim())
          .map((e) => `${Math.round(e.getBoundingClientRect().height)}px "${(e.textContent ?? '').trim().slice(0, 30)}" ${e.className.replace(/\s+/g, '.')}`),
      );
      assert(blank.length === 0, `recorded spans that are slivers or have no text: ${blank.join(' | ')}`);
      await shot('timetable-week');
      return `${plan} planned, ${actual} actual, none blank`;
    });

    await step('timetable: day view', async () => {
      await page.getByRole('button', { name: '일', exact: true }).click();
      await page.waitForTimeout(500);
      await ev(meeting.title).waitFor();
      const cut = await cutRows();
      assert(cut.length === 0, `cut text rows: ${cut.slice(0, 4).join(' | ')}`);
      await shot('timetable-day');
    });

    await step('timetable: drag a block one hour later (PATCH start_at and end_at)', async () => {
      const mark = requests.length;
      const box = await ev(meeting.title).boundingBox();
      const from = { x: box.x + box.width / 2, y: box.y + 10 };
      await drag(from, { x: from.x, y: from.y + SLOT * 2 });
      await page.waitForTimeout(600);
      const patches = since(mark, 'PATCH', /\/items\//);
      assert(patches.length === 1, `expected 1 PATCH, saw ${patches.length}`);
      const now = await getItem(meeting.id);
      assert(ms(now.start_at) - ms(meeting.start_at) === 3600_000 && ms(now.end_at) - ms(meeting.end_at) === 3600_000,
        `moved ${(ms(now.start_at) - ms(meeting.start_at)) / 60000} / ${(ms(now.end_at) - ms(meeting.end_at)) / 60000} minutes`);
      return `${meeting.start_at} -> ${now.start_at}`;
    });

    await step('timetable: resize a block by its lower edge (end_at only)', async () => {
      const mark = requests.length;
      const target = ev(filter.title);
      await target.hover();
      const box = await target.boundingBox();
      const from = { x: box.x + box.width / 2, y: box.y + box.height - 2 };
      await drag(from, { x: from.x, y: from.y + SLOT });
      await page.waitForTimeout(600);
      const patches = since(mark, 'PATCH', /\/items\//);
      assert(patches.length === 1, `expected 1 PATCH, saw ${patches.length}`);
      const now = await getItem(filter.id);
      assert(ms(now.start_at) === ms(filter.start_at), 'start_at moved during a resize');
      assert(ms(now.end_at) - ms(filter.end_at) === 1800_000, `end moved ${(ms(now.end_at) - ms(filter.end_at)) / 60000} minutes`);
      return `${filter.end_at} -> ${now.end_at}`;
    });

    await step('timetable: dragging over free time creates a block and opens its properties', async () => {
      const mark = requests.length;
      // Anchor on a block whose start is known, then aim at 21:00-22:00 of the same day.
      const anchor = await ev(prep.title).boundingBox();
      const startHour = (ms(prep.start_at) - ms(`${T}T00:00:00+09:00`)) / 3600_000;
      const yOf = (hour) => anchor.y + (hour - startHour) * SLOT * 2;
      const x = anchor.x + anchor.width / 2;
      await drag({ x, y: yOf(21) + 2 }, { x, y: yOf(22) - 4 });
      const panel = page.locator('aside.panel');
      await panel.getByLabel('제목').waitFor();
      const posts = since(mark, 'POST', /\/items$/);
      assert(posts.length === 1 && /"kind":"block"/.test(posts[0].body ?? ''), 'no block was created');
      await panel.getByLabel('제목').fill('통합 점검 블록');
      await page.keyboard.press('Enter');
      await panel.getByText(/저장됨/).waitFor();
      await shot('timetable-new-block');
      const created = (await lite('block')).find((b) => b.title === '통합 점검 블록');
      assert(created, 'the new block is not on the server under its new title');
      assert(localInput(created.start_at).endsWith('T21:00') && localInput(created.end_at).endsWith('T22:00'),
        `block is ${localInput(created.start_at)} - ${localInput(created.end_at)}`);
      assert(created.local_date === T, `local_date ${created.local_date}`);
      await closePanel();
      await ev('통합 점검 블록').waitFor();
      return `${localInput(created.start_at)} - ${localInput(created.end_at)}`;
    });

    await step('timetable: actual spans cannot be dragged, clicking one opens the entry', async () => {
      const mark = requests.length;
      const span = page.locator('.ec-event.ws-actual').first();
      const box = await span.boundingBox();
      const from = { x: box.x + box.width / 2, y: box.y + 6 };
      await drag(from, { x: from.x, y: from.y + SLOT * 3 });
      await page.waitForTimeout(400);
      assert(since(mark, 'PATCH', /\/items\//).length === 0, 'an actual span was moved');
      if (await page.locator('aside.panel').count()) await closePanel();
      await page.locator('.ec-event.ws-actual').first().click();
      await page.locator('aside.panel').getByText('Claude Code').waitFor();
      await closePanel();
    });
  }

  // =====================================================================================
  // gantt
  // =====================================================================================
  if (wants('gantt')) {
    // A task far in the past stretches the time scale: the chart must still open around today.
    await apiPost('/items', {
      kind: 'task', title: '오래된 점검 태스크', tags: ['샘플'],
      start_at: `${addDays(T, -50)}T00:00:00Z`, end_at: `${addDays(T, -46)}T09:00:00Z`,
    });
    const tasks = await lite('task');
    const bar = (title) => page.locator('.wx-bar', { hasText: title });
    const DAY = 34; // px per day (cellWidth in Gantt.svelte)
    const shipping = byTitle(tasks, '배송비 계산 정리');
    const web = byTitle(tasks, '웹 화면 붙이기');
    const schema = byTitle(tasks, '스키마와 마이그레이션');
    const fold = byTitle(tasks, '이벤트 접기(fold)');
    const login = byTitle(tasks, '로그인과 세션');
    const search = byTitle(tasks, '한국어 검색');
    const webhook = byTitle(tasks, '결제 웹훅 검증');
    const cancel = byTitle(tasks, '주문 취소 재고 복원 버그');
    const scheduled = tasks.filter((t) => t.start_at).length;

    await step('gantt: every dated task has a bar and all bars can be reached', async () => {
      await page.goto(`${BASE}/gantt`);
      await page.locator('.wx-bar').first().waitFor();
      await page.waitForTimeout(400);
      const bars = await page.locator('.wx-bar').count();
      assert(bars === scheduled, `expected ${scheduled} bars, saw ${bars}`);
      // On first paint today's column and the bars around it are inside the visible chart area,
      // although the time scale starts 50 days earlier.
      const area = await page.locator('.wx-chart').boundingBox();
      const b = await bar(web.title).boundingBox();
      assert(b && b.x >= area.x && b.x + Math.min(b.width, 60) <= area.x + area.width, `the bar of "${web.title}" starts outside the visible chart (${Math.round(b?.x ?? -1)} vs ${Math.round(area.x)}..${Math.round(area.x + area.width)})`);
      const today = await page.locator('.wx-chart .ws-today').first().boundingBox();
      assert(today && today.x >= area.x && today.x <= area.x + area.width, 'today is not marked inside the visible chart');
      await shot('gantt');
      await page.locator('.wx-bar').first().waitFor();
      return `${bars} bars`;
    });

    await step('gantt: at 1024x700 the timeline is still there', async () => {
      const measure = () =>
        page.evaluate(() => {
          const chart = document.querySelector('.chart .wx-chart')?.getBoundingClientRect();
          const bars = [...document.querySelectorAll('.wx-bar')].filter((b) => {
            const r = b.getBoundingClientRect();
            return chart && r.width > 0 && r.right > chart.left && r.left < chart.right;
          }).length;
          return { chart: chart ? Math.round(chart.width) : 0, bars, side: document.querySelector('aside.side') ? 'shown' : 'none' };
        });
      const wide = await measure();
      await page.setViewportSize({ width: 1024, height: 700 });
      await page.goto(`${BASE}/gantt`);
      await page.locator('.wx-bar').first().waitFor();
      await page.waitForTimeout(400);
      const narrow = await measure();
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      await shot('gantt-1024');
      await page.setViewportSize({ width: 1440, height: 900 });
      await page.goto(`${BASE}/gantt`);
      await page.locator('.wx-bar').first().waitFor();
      await page.waitForTimeout(400);
      assert(narrow.chart >= 400 && narrow.bars > 0, `at 1024 the chart is ${narrow.chart}px wide with ${narrow.bars} bars in view`);
      assert(overflow <= 0, `the page scrolls sideways by ${overflow}px at 1024`);
      // the seed has no undated task, so the side list takes no room at all
      assert(wide.side === 'none' && narrow.side === 'none', `side list: ${wide.side} / ${narrow.side}`);
      return `chart ${wide.chart}px at 1440, ${narrow.chart}px at 1024 (${narrow.bars} bars in view)`;
    });

    await step('gantt: selecting a task shows actual time and its sessions', async () => {
      // a task whose session link the journal section above did not touch
      await bar(fold.title).click();
      await page.locator('.detail .sessions li').first().waitFor();
      const href = await page.locator('.detail .sessions a').first().getAttribute('href');
      assert(/^\/journal\/\d{4}-\d{2}-\d{2}\?item=/.test(href ?? ''), `session link is ${href}`);
      await shot('gantt-selected');
      await page.locator('.wx-bar').first().waitFor();
    });

    await step('gantt: drag a bar two days later (PATCH start_at and end_at)', async () => {
      const mark = requests.length;
      const target = bar(shipping.title);
      await target.scrollIntoViewIfNeeded();
      const box = await target.boundingBox();
      const from = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
      await drag(from, { x: from.x + DAY * 2, y: from.y });
      await page.waitForTimeout(700);
      const patches = since(mark, 'PATCH', /\/items\//);
      assert(patches.length === 1, `expected 1 PATCH, saw ${patches.length}`);
      const now = await getItem(shipping.id);
      const two = 2 * 86400_000;
      assert(ms(now.start_at) - ms(shipping.start_at) === two && ms(now.end_at) - ms(shipping.end_at) === two,
        `moved ${(ms(now.start_at) - ms(shipping.start_at)) / 3600000}h / ${(ms(now.end_at) - ms(shipping.end_at)) / 3600000}h`);
      return `${shipping.start_at} -> ${now.start_at}`;
    });

    await step('gantt: stretch a bar by its right end (end_at only)', async () => {
      const mark = requests.length;
      const target = bar(cancel.title);
      await target.scrollIntoViewIfNeeded();
      const box = await target.boundingBox();
      const from = { x: box.x + box.width - 5, y: box.y + box.height / 2 };
      await drag(from, { x: from.x + DAY, y: from.y });
      await page.waitForTimeout(700);
      const patches = since(mark, 'PATCH', /\/items\//);
      assert(patches.length === 1, `expected 1 PATCH, saw ${patches.length}`);
      const now = await getItem(cancel.id);
      assert(ms(now.start_at) === ms(cancel.start_at), 'start_at moved during a resize');
      assert(ms(now.end_at) - ms(cancel.end_at) === 86400_000, `end moved ${(ms(now.end_at) - ms(cancel.end_at)) / 3600000}h`);
      return `${cancel.end_at} -> ${now.end_at}`;
    });

    await step('gantt: a cyclic dependency from the form is refused with a message', async () => {
      const mark = requests.length;
      await bar(schema.title).scrollIntoViewIfNeeded();
      await bar(schema.title).dblclick();
      const panel = page.locator('aside.panel');
      await panel.getByLabel('선행 태스크 추가').selectOption(login.id);
      await expecting([[409, /\/api\/v1\/links$/]], async () => {
        await panel.getByRole('button', { name: '추가' }).click();
        await panel.getByRole('alert').filter({ hasText: '순환 의존' }).waitFor();
      });
      await shot('gantt-cycle');
      assert(since(mark, 'PUT', /\/links$/).length === 1, 'no PUT /links');
      const g = await apiGet('/gantt');
      assert(!g.links.some((l) => l.src === schema.id && l.dst === login.id), 'the cyclic link was stored');
      await closePanel();
    });

    await step('gantt: draw a dependency in the chart (end of one bar to the start of another)', async () => {
      const mark = requests.length;
      await bar(webhook.title).scrollIntoViewIfNeeded();
      await bar(webhook.title).hover();
      await bar(webhook.title).locator('.wx-link.wx-right').click();
      await bar(cancel.title).hover();
      await bar(cancel.title).locator('.wx-link.wx-left').click();
      await page.waitForTimeout(500);
      const puts = since(mark, 'PUT', /\/links$/);
      assert(puts.length === 1, `expected 1 PUT /links, saw ${puts.length}`);
      const g = await apiGet('/gantt');
      assert(g.links.some((l) => l.src === cancel.id && l.dst === webhook.id), 'the drawn link is not on the server (src = later task, dst = predecessor)');
      return 'cancel task now depends on the webhook task';
    });

    await step('gantt: a cyclic dependency drawn in the chart is refused and the line removed', async () => {
      const lines = await page.locator('.wx-links polyline, .wx-links path, svg.wx-links *').count();
      await bar(web.title).scrollIntoViewIfNeeded();
      await bar(web.title).hover();
      await bar(web.title).locator('.wx-link.wx-right').click();
      await bar(search.title).hover();
      await expecting([[409, /\/api\/v1\/links$/]], async () => {
        await bar(search.title).locator('.wx-link.wx-left').click();
        await page.locator('.banner[role="alert"]').filter({ hasText: '순환' }).waitFor();
      });
      await page.waitForTimeout(300);
      const after = await page.locator('.wx-links polyline, .wx-links path, svg.wx-links *').count();
      assert(after === lines, `the refused line is still drawn (${lines} -> ${after})`);
      const g = await apiGet('/gantt');
      assert(!g.links.some((l) => l.src === search.id && l.dst === web.id), 'the cyclic link was stored');
      await page.getByRole('button', { name: '알림 닫기' }).click();
    });

    await step('gantt: remove a dependency from the form', async () => {
      const mark = requests.length;
      await bar(cancel.title).dblclick();
      const panel = page.locator('aside.panel');
      await panel.locator('.deps li', { hasText: webhook.title }).waitFor();
      await panel.getByRole('button', { name: new RegExp(`${webhook.title} 연결 끊기`) }).click();
      await panel.locator('.deps li', { hasText: webhook.title }).waitFor({ state: 'detached' });
      assert(since(mark, 'DELETE', /\/links\?/).length === 1, 'no DELETE /links');
      const g = await apiGet('/gantt');
      assert(!g.links.some((l) => l.src === cancel.id && l.dst === webhook.id), 'the link is still on the server');
      await closePanel();
    });

    await step('gantt: edit a task in the form (title, status, progress)', async () => {
      await bar(shipping.title).dblclick();
      const panel = page.locator('aside.panel');
      await panel.getByLabel('제목').fill('배송비 계산 정리 (점검)');
      await page.keyboard.press('Enter');
      await panel.getByLabel('상태').selectOption('done');
      await panel.locator('input[type="range"]').fill('100');
      await page.waitForTimeout(500);
      await shot('gantt-task-form');
      const now = await getItem(shipping.id);
      assert(now.title === '배송비 계산 정리 (점검)' && now.status === 'done' && now.progress === 100, `task on the server: ${now.title} / ${now.status} / ${now.progress}`);
      await closePanel();
      await bar('배송비 계산 정리 (점검)').waitFor();
    });

    await step('gantt: a new task starts without dates and moves to the chart once it has them', async () => {
      const mark = requests.length;
      await page.getByRole('button', { name: '새 태스크' }).first().click();
      const panel = page.locator('aside.panel');
      await panel.getByLabel('제목').waitFor();
      await panel.getByLabel('제목').fill('통합 점검 태스크');
      await page.keyboard.press('Enter');
      await page.locator('.unsched button', { hasText: '통합 점검 태스크' }).waitFor();
      assert(since(mark, 'POST', /\/items$/).length === 1, 'no POST /items');
      await panel.locator('#prop-start').fill(`${addDays(T, 1)}T09:00`);
      await panel.locator('#prop-start').blur();
      await panel.locator('#prop-end').fill(`${addDays(T, 3)}T18:00`);
      await panel.locator('#prop-end').blur();
      await bar('통합 점검 태스크').waitFor();
      assert((await page.locator('.unsched button', { hasText: '통합 점검 태스크' }).count()) === 0, 'task is still listed as undated');
      const created = (await lite('task')).find((t) => t.title === '통합 점검 태스크');
      assert(created && created.status === 'todo' && localInput(created.start_at) === `${addDays(T, 1)}T09:00`, 'task dates not stored');
      await closePanel();
    });

    await step('gantt: project filter', async () => {
      await page.locator('.view-head select').selectOption('shop-api');
      await page.waitForTimeout(600);
      const shown = await page.locator('.wx-bar').count();
      const want = (await apiGet('/gantt?project=shop-api')).tasks.filter((t) => t.start_at).length;
      assert(shown === want, `expected ${want} bars for shop-api, saw ${shown}`);
      await page.locator('.view-head select').selectOption('');
      await page.waitForTimeout(400);
      return `${shown} bars`;
    });
  }

  // =====================================================================================
  // search
  // =====================================================================================
  if (wants('search')) {
    const rowsText = () => page.locator('.row-link .title').allInnerTexts();
    const totalShown = async () => Number((await page.locator('p.count strong').innerText()).trim());
    const searchFor = async (q) => {
      await page.getByLabel('검색어', { exact: true }).fill(q);
      await page.waitForURL((u) => new URL(u).searchParams.get('q') === q);
      await page.waitForTimeout(350);
    };
    const serverTotal = async (params) => (await apiGet(`/search?${new URLSearchParams(params)}`)).total;

    await step('search: a two-letter Korean word, grouped by day with highlights', async () => {
      await page.goto(`${BASE}/search?q=${encodeURIComponent('회의')}`);
      await page.locator('.day mark').first().waitFor();
      const marks = await page.locator('.day mark').allInnerTexts();
      const groups = await page.locator('section.day').count();
      assert(marks.length > 0 && marks.every((m) => m === '회의'), `highlights: ${marks.slice(0, 5)}`);
      assert((await totalShown()) === (await serverTotal({ q: '회의' })), 'result count differs from the server');
      // each result sits under the day the server filed it
      const api = await apiGet(`/search?q=${encodeURIComponent('회의')}`);
      const days = new Set(api.results.map((r) => r.date));
      assert(groups === days.size, `${groups} day groups, the server has ${days.size} dates`);
      // snippets are shown as text, without Markdown marks
      const snippets = await page.locator('.day .snippet').allInnerTexts();
      const raw = snippets.filter((t) => /(^|\s)#{1,6}\s|\*\*|`|\[\[|\]\]/.test(t));
      assert(snippets.length > 0 && raw.length === 0, `snippets with Markdown marks: ${raw.slice(0, 3).join(' | ')}`);
      await shot('search');
      return `${groups} day groups, ${marks.length} highlights, ${snippets.length} clean snippets`;
    });

    await step('search: a longer Korean word and a file name', async () => {
      await searchFor('페이지네이션');
      await page.locator('.day mark', { hasText: '페이지네이션' }).first().waitFor();
      const a = await totalShown();
      assert(a === (await serverTotal({ q: '페이지네이션' })) && a > 0, `페이지네이션: ${a}`);
      await searchFor('auth.rs');
      await page.locator('.day mark', { hasText: 'auth.rs' }).first().waitFor();
      const b = await totalShown();
      assert(b === (await serverTotal({ q: 'auth.rs' })) && b > 0, `auth.rs: ${b}`);
      // a path that only exists in the recorded facts (edited files), not in any body
      await searchFor('orders/list.rs');
      await page.locator('.row-link').first().waitFor();
      const c = await totalShown();
      assert(c > 0, 'orders/list.rs found nothing');
      await shot('search-file');
      return `페이지네이션 ${a}, auth.rs ${b}, orders/list.rs ${c}`;
    });

    await step('search: filter chips narrow the result and are kept in the address', async () => {
      await searchFor('회의');
      await page.getByRole('button', { name: '문서', exact: true }).click();
      await page.waitForURL(/kind=page/);
      await page.waitForTimeout(400);
      let kinds = await page.locator('.row-link .kind').allInnerTexts();
      assert(kinds.length > 0 && kinds.every((k) => k === '문서'), `kinds: ${kinds.join(',')}`);
      assert((await totalShown()) === (await serverTotal({ q: '회의', kind: 'page' })), 'count differs for kind=page');
      await page.getByRole('group', { name: '필터' }).getByRole('button', { name: '전체' }).first().click();
      await page.getByRole('button', { name: 'Claude Code', exact: true }).click();
      await page.waitForURL(/source=claude_code/);
      await page.waitForTimeout(400);
      kinds = await page.locator('.row-link .kind').allInnerTexts();
      assert(kinds.length > 0 && kinds.every((k) => k === '일지'), `kinds with source filter: ${kinds.join(',')}`);
      // tag + date range, no text
      await page.getByRole('button', { name: /필터 \d개 지우기/ }).click();
      await page.getByLabel('검색어', { exact: true }).fill('');
      await page.getByLabel('태그').selectOption('회의');
      await page.waitForURL(/tag=/);
      await page.getByLabel('시작 날짜').fill(addDays(T, -3));
      await page.getByLabel('끝 날짜').fill(addDays(T, -1));
      await page.waitForURL(/from=.*to=/);
      await page.waitForTimeout(500);
      const want = await serverTotal({ tag: '회의', from: addDays(T, -3), to: addDays(T, -1) });
      const got = (await page.locator('p.count strong').count()) ? await totalShown() : 0;
      assert(got === want, `tag + range: UI ${got}, server ${want}`);
      const heads = await page.locator('section.day h2 a').evaluateAll((els) => els.map((a) => a.getAttribute('href')));
      assert(heads.every((h) => h >= `/journal/${addDays(T, -3)}` && h <= `/journal/${addDays(T, -1)}`), `groups outside the range: ${heads}`);
      await shot('search-filters');
      return `tag 회의 in range: ${got}`;
    });

    await step('search: nothing found', async () => {
      await page.goto(`${BASE}/search`);
      await page.getByLabel('검색어', { exact: true }).fill('없는낱말zzz');
      await page.getByText('맞는 항목이 없습니다').waitFor();
      await shot('search-empty');
    });

    await step('search: a result opens the item in its own view', async () => {
      await page.goto(`${BASE}/search?q=${encodeURIComponent('커서 기반 페이지네이션')}&kind=entry`);
      await page.locator('.row-link').first().click();
      await page.waitForURL(/\/journal\/\d{4}-\d{2}-\d{2}\?item=/);
      await page.locator('article.card.highlighted').waitFor();
      await page.goto(`${BASE}/search?q=${encodeURIComponent('주간 회의')}&kind=block`);
      await page.locator('.row-link').first().click();
      await page.waitForURL(/\/timetable\?item=/);
      await page.locator('aside.panel').getByLabel('제목').waitFor();
      await closePanel();
    });

    await step('palette: Ctrl+K from another view, Enter opens the first hit', async () => {
      await page.goto(`${BASE}/gantt`);
      await page.locator('.wx-bar').first().waitFor();
      await page.keyboard.press('Control+k');
      await page.getByLabel('검색어', { exact: true }).fill('설계 메모');
      await page.locator('dialog .row-link').first().waitFor();
      await shot('palette');
      await page.keyboard.press('Enter');
      await page.waitForURL(/\/pages\/01/);
      await page.locator('.doc-editor .ws-prose h1').waitFor();
      return await page.locator('input.title').inputValue();
    });
  }

  // =====================================================================================
  // theme switch, session
  // =====================================================================================
  // =====================================================================================
  // board (work_state) and projects
  // =====================================================================================
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  const lastPatchBody = (mark) => {
    const list = since(mark, 'PATCH', /\/items\//);
    return list.length ? JSON.parse(list[list.length - 1].body) : null;
  };
  /** Light and dark at 1024px wide, then back to the normal window. */
  const shotNarrow = async (name) => {
    await page.setViewportSize({ width: 1024, height: 768 });
    await page.waitForTimeout(200);
    const over = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    assert(over <= 0, `the page scrolls sideways by ${over}px at 1024px`);
    await shot(`${name}-1024`);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.waitForTimeout(200);
  };

  if (wants('board')) {
    const col = (st) => page.locator(`[data-col="${st}"]`);
    const bcard = (title) => page.locator('.bcard', { hasText: title });
    const colTitles = (st) => col(st).locator('.bcard .title').allInnerTexts();
    const boardApi = (qs = '') => apiGet(`/board${qs}`);
    const orderMatches = async (st, qs = '') => {
      const dom = await colTitles(st);
      const api = (await boardApi(qs)).columns[st].map((c) => c.title);
      assert(same(dom, api), `${st}: screen ${JSON.stringify(dom)} vs server ${JSON.stringify(api)}`);
      return dom;
    };
    const dragCardTo = async (title, point) => {
      const box = await bcard(title).first().boundingBox();
      await page.mouse.move(box.x + box.width / 2, box.y + 12);
      await page.mouse.down();
      await page.mouse.move(box.x + box.width / 2 + 10, box.y + 22, { steps: 3 });
      const { x, y } = await point();
      await page.mouse.move(x, y, { steps: 12 });
      await page.mouse.move(x, y + 1);
    };
    const above = (title) => async () => {
      const b = await bcard(title).first().boundingBox();
      return { x: b.x + b.width / 2, y: b.y + 5 };
    };
    const NEW = '보드에서 만든 할 일';

    await step('board: four columns in the server order, with counts; 취소 collapsed', async () => {
      await page.goto(`${BASE}/journal`);
      await page.getByRole('link', { name: '보드', exact: true }).click();
      await page.waitForURL('**/board');
      await col('doing').locator('.bcard').first().waitFor();
      const api = await boardApi();
      for (const st of ['todo', 'doing', 'done']) await orderMatches(st);
      assert((await col('cancelled').getAttribute('class')).includes('collapsed'), '취소 is not collapsed');
      assert((await col('cancelled').locator('.count').innerText()).trim() === String(api.counts.cancelled), 'collapsed count');
      await shot('board');
      return ['todo', 'doing', 'done', 'cancelled'].map((st) => `${st} ${api.columns[st].length}/${api.counts[st]}`).join(', ');
    });
    await step('board: quick-add a task on top of 대기; the server stores a task with status = work_state', async () => {
      const mark = requests.length;
      await page.getByRole('button', { name: '대기 열에 할 일 추가' }).click();
      await page.keyboard.type(NEW);
      await page.keyboard.press('Enter');
      await bcard(NEW).waitFor();
      await page.keyboard.press('Escape');
      assert(since(mark, 'POST', /\/items$/).length === 1, 'not exactly one POST');
      const order = await orderMatches('todo');
      assert(order[0] === NEW, `not on top: ${order.join(' | ')}`);
      const stored = (await boardApi()).columns.todo[0];
      assert(stored.kind === 'task' && stored.status === 'todo' && stored.work_state === 'todo' && stored.work_state_at, JSON.stringify(stored));
    });
    await step('board: drag to another column between two cards (one PATCH), then reorder within the column', async () => {
      let mark = requests.length;
      const doing = await colTitles('doing');
      await dragCardTo(NEW, above(doing[1]));
      await page.locator('.drop-line').waitFor();
      await shot('board-drag');
      await page.mouse.up();
      await col('doing').locator('.bcard', { hasText: NEW }).waitFor();
      await sleep(250);
      const patches = since(mark, 'PATCH', /\/items\//);
      assert(patches.length === 1, `${patches.length} PATCHes`);
      const body = JSON.parse(patches[0].body);
      assert(body.work_state === 'doing' && typeof body.sort_key === 'number', patches[0].body);
      let order = await orderMatches('doing');
      assert(order[1] === NEW, `landed at ${order.indexOf(NEW)}`);
      const task = (await boardApi()).columns.doing.find((c) => c.title === NEW);
      assert(task.status === 'doing', 'the task status did not follow the column');
      mark = requests.length;
      await dragCardTo(NEW, above(order[0]));
      await page.mouse.up();
      await sleep(300);
      order = await orderMatches('doing');
      assert(order[0] === NEW, `reorder: ${order.join(' | ')}`);
      assert(!('work_state' in (lastPatchBody(mark) ?? { work_state: 1 })), 'a reorder should only send sort_key');
      return patches[0].body;
    });
    await step('board: keyboard - Shift+arrows move the focused card and keep the focus; the menu moves it back', async () => {
      const card = bcard(NEW);
      const id = await card.getAttribute('id');
      const focused = () => page.evaluate(() => document.activeElement?.id ?? '');
      await card.focus();
      let mark = requests.length;
      await page.keyboard.press('Shift+ArrowRight');
      await col('done').locator(`#${id}`).waitFor();
      await sleep(250);
      assert(lastPatchBody(mark)?.work_state === 'done', JSON.stringify(lastPatchBody(mark)));
      assert((await focused()) === id, 'focus did not follow the card');
      await orderMatches('done');
      await page.keyboard.press('Shift+ArrowDown');
      await sleep(350);
      const order = await orderMatches('done');
      assert(order[1] === NEW, `after down: ${order.join(' | ')}`);
      await card.locator('.menu-btn').focus();
      await page.keyboard.press('Enter');
      await page.getByRole('menu').waitFor();
      await shot('board-menu');
      await page.getByRole('menu').getByRole('menuitem', { name: '대기로 옮기기' }).click();
      await col('todo').locator(`#${id}`).waitFor();
      await sleep(250);
      await orderMatches('todo');
    });
    await step('board: a refused move goes back to where it was and says so', async () => {
      const before = { todo: await colTitles('todo'), doing: await colTitles('doing') };
      await page.route('**/api/v1/items/*', (route) =>
        route.request().method() === 'PATCH'
          ? route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ error: 'internal', message: '일부러 낸 오류' }) })
          : route.fallback(),
      );
      await expecting([[500, /\/items\//]], async () => {
        await dragCardTo(NEW, above(before.doing[0]));
        await page.mouse.up();
        await page.locator('.toast.error', { hasText: '되돌렸습니다' }).waitFor();
      });
      await page.unroute('**/api/v1/items/*');
      await sleep(350);
      assert(same(before, { todo: await colTitles('todo'), doing: await colTitles('doing') }), 'the board was not restored');
      await orderMatches('todo');
      await page.locator('.toast.error').getByRole('button', { name: '알림 닫기' }).click();
    });
    await step('journal: 보드에 올리기 on a card, change the state on the open card, clear it; never a tag, never a locked field', async () => {
      const entry = entriesAll.find((e) => e.local_date === T && e.status !== 'trivial' && e.source === 'claude_code' && !e.work_state);
      assert(entry, 'no session entry without a state today');
      const beforeItem = await getItem(entry.id);
      await page.goto(`${BASE}/journal`);
      const card = page.locator(`#entry-${entry.id}`);
      await card.locator('.head').waitFor();
      if ((await card.locator('.head').getAttribute('aria-expanded')) === 'true') await card.locator('.head').click();
      let mark = requests.length;
      await card.hover();
      await card.getByRole('button', { name: '보드에 올리기' }).click();
      await card.locator('.badges .wstate.s-todo').waitFor();
      assert(same(lastPatchBody(mark), { work_state: 'todo' }), JSON.stringify(lastPatchBody(mark)));
      let stored = await getItem(entry.id);
      assert(stored.work_state === 'todo' && stored.work_state_at, 'not stored');
      assert(same(stored.tags, beforeItem.tags) && same(stored.locked_fields, beforeItem.locked_fields) && stored.status === beforeItem.status, 'tags, locked_fields or status changed');
      await shot('journal-state');
      await card.locator('.head').click();
      await card.locator('.detail').waitFor();
      await card.getByLabel('진행 상태').selectOption('doing');
      await card.locator('.badges .wstate.s-doing').waitFor();
      assert((await getItem(entry.id)).work_state === 'doing', 'doing not stored');
      await shot('journal-state-open');
      // the board shows it, and opens it back here
      await page.goto(`${BASE}/board`);
      await col('doing').locator('.bcard', { hasText: entry.title }).locator('.title').click();
      await page.waitForURL(new RegExp(`/journal/${T}\\?item=${entry.id}`));
      await page.locator(`#entry-${entry.id}.open`).waitFor();
      mark = requests.length;
      await page.locator(`#entry-${entry.id}`).getByLabel('진행 상태').selectOption('');
      await page.locator(`#entry-${entry.id} .badges .wstate`).waitFor({ state: 'detached' });
      stored = await getItem(entry.id);
      assert(stored.work_state === null && stored.work_state_at === null, 'the state was not cleared');
      return entry.title;
    });
    await step('board: filters, the 30 days / all toggle, a task form follows its 상태; 1024px', async () => {
      await page.goto(`${BASE}/board`);
      await col('doing').locator('.bcard').first().waitFor();
      const api = await boardApi();
      const proj = api.projects[0];
      await page.getByLabel('프로젝트').selectOption(proj);
      await page.waitForURL(new RegExp(`project=${encodeURIComponent(proj)}`));
      await sleep(350);
      const chips = await page.locator('.bcard .chip.project').allInnerTexts();
      assert(chips.length > 0 && chips.every((c) => c === proj), `project filter: ${chips.join(',')}`);
      for (const st of ['todo', 'doing', 'done']) await orderMatches(st, `?project=${encodeURIComponent(proj)}`);
      await page.getByLabel('프로젝트').selectOption('');
      await sleep(300);
      await page.getByLabel('카드 찾기').fill('없는낱말zzz');
      await page.getByText('조건에 맞는 카드가 없습니다').waitFor();
      await page.getByRole('button', { name: '필터 지우기' }).click();
      await page.getByRole('group', { name: '완료·취소' }).getByRole('button', { name: '전체' }).click();
      await sleep(350);
      assert((await colTitles('done')).length === (await boardApi('?done_days=0')).columns.done.length, '전체');
      await page.getByRole('group', { name: '완료·취소' }).getByRole('button', { name: /최근 30일/ }).click();
      await sleep(300);
      await bcard(NEW).locator('.title').click();
      const panel = page.locator('aside.panel');
      await panel.getByLabel('상태').selectOption('cancelled');
      await sleep(400);
      await closePanel();
      const item = (await boardApi()).columns.cancelled.find((c) => c.title === NEW);
      assert(item && item.status === 'cancelled' && item.work_state === 'cancelled', 'status and work_state differ after the form');
      assert((await col('cancelled').locator('.count').innerText()).trim() === '1', 'the collapsed column count did not follow');
      await shotNarrow('board');
    });
  }

  if (wants('projects')) {
    const projectApi = (name) => apiGet(`/projects/${name === '' ? '~none' : encodeURIComponent(name)}`);
    await step('projects: list ordered by recent work; counts match the server', async () => {
      await page.goto(`${BASE}/journal`);
      await page.getByRole('link', { name: '프로젝트', exact: true }).click();
      await page.waitForURL('**/projects');
      await page.locator('.prow').first().waitFor();
      const api = (await apiGet('/projects')).projects;
      const names = await page.locator('.prow .name').allInnerTexts();
      assert(names.length === api.length, `${names.length} rows for ${api.length} projects`);
      const real = api.filter((x) => x.name !== '' && x.count > 0);
      assert(same(names.slice(0, real.length), real.map((x) => x.name)), `order: ${names.join(', ')}`);
      const first = real[0];
      const text = (await page.locator('.prow').first().innerText()).replace(/\s+/g, ' ');
      assert(text.includes(`${first.sessions} 세션`) && (!first.last_title || text.includes(first.last_title)), `first row: ${text}`);
      await page.locator('.wk.on').first().waitFor();
      await shot('projects');
      await shotNarrow('projects');
      return names.join(', ');
    });
    await step('project page: sessions, days with state controls, files, items; a day state is stored', async () => {
      const list = (await apiGet('/projects')).projects.filter((x) => x.name !== '' && x.sessions > 0);
      const name = list[0].name;
      await page.locator('.prow .name', { hasText: name }).first().click();
      await page.waitForURL(`**/projects/${encodeURIComponent(name)}`);
      await page.locator('.session').first().waitFor();
      const api = await projectApi(name);
      assert((await page.locator('.session').count()) === api.sessions.length, 'session count');
      const facts = (await page.locator('header.facts').innerText()).replace(/\s+/g, ' ');
      assert(facts.includes(`${api.project.sessions} 세션`) && facts.includes(`${api.project.entries} 일지 칸`), `header: ${facts}`);
      assert((await page.locator('.session.open').count()) === 1, 'the latest session should start open');
      const day = page.locator('.session.open .days li').first();
      const entry = api.sessions[0].entries[0];
      const mark = requests.length;
      const want = entry.work_state === 'doing' ? 'done' : 'doing';
      await day.getByLabel('진행 상태').selectOption(want);
      await sleep(400);
      assert(same(lastPatchBody(mark), { work_state: want }), JSON.stringify(lastPatchBody(mark)));
      assert((await getItem(entry.id)).work_state === want, 'the day state was not stored');
      const after = await projectApi(name);
      const shownDoing = (await page.locator('.bcounts .bc', { hasText: WORK_LABEL[want] }).locator('strong').innerText()).trim();
      assert(shownDoing === String(after.project.work_states[want]), `board count ${shownDoing} vs ${after.project.work_states[want]}`);
      const href = await day.locator('a.day').getAttribute('href');
      assert(new RegExp(`^/journal/\\d{4}-\\d{2}-\\d{2}\\?item=${entry.id}$`).test(href), `day link ${href}`);
      await shot('project-detail');
      await shotNarrow('project-detail');
      return `${name}: ${api.sessions.length} sessions, ${api.top_files.length} files, ${api.items.length} other items`;
    });
    await step('project page: note - first save is a PUT, later ones PATCH with If-Match; it is a page', async () => {
      const name = decodeURIComponent(new URL(page.url()).pathname.split('/').pop());
      let mark = requests.length;
      await page.locator('.note-read').click();
      const note = page.locator('.note .ws-prose');
      await note.waitFor();
      await page.keyboard.type('무엇을 하는 프로젝트인지. **지금** 어디까지 왔는지');
      await page.locator('h1.view-title').click();
      await sleep(500);
      let writes = requests.slice(mark).filter((r) => r.method !== 'GET');
      assert(writes.length === 1 && writes[0].method === 'PUT' && /\/note$/.test(writes[0].path), `first save: ${writes.map((r) => `${r.method} ${r.path}`)}`);
      mark = requests.length;
      await note.click();
      await page.keyboard.press('Control+End');
      await page.keyboard.type(' (고침)');
      await page.locator('h1.view-title').click();
      await sleep(500);
      writes = requests.slice(mark).filter((r) => r.method !== 'GET');
      assert(writes.length === 1 && writes[0].method === 'PATCH' && writes[0].headers['if-match'], `second save: ${writes.map((r) => `${r.method} ${r.path}`)}`);
      const stored = (await projectApi(name)).note;
      assert(stored && stored.kind === 'page' && stored.body_md.includes('**지금**') && stored.body_md.includes('(고침)'), JSON.stringify(stored?.body_md));
      await shot('project-detail-note');
    });
    await step('project page: rename moves everything; a merge warns first; chips link to the project', async () => {
      const api = (await apiGet('/projects')).projects.filter((x) => x.name !== '' && x.count > 0);
      const small = api[api.length - 1];
      const other = api[0].name === small.name ? api[1] : api[0];
      await page.goto(`${BASE}/projects/${encodeURIComponent(small.name)}`);
      await page.getByRole('button', { name: '이름 바꾸기' }).click();
      const dialog = page.locator('dialog.rename');
      const renamed = `${small.name}-renamed`;
      await dialog.getByLabel('새 이름').fill(renamed);
      await dialog.getByRole('button', { name: '이름 바꾸기' }).click();
      await page.waitForURL(`**/projects/${encodeURIComponent(renamed)}`);
      await page.locator('header.facts').waitFor();
      const moved = await projectApi(renamed);
      assert(moved.project.count === small.count && moved.project.sessions === small.sessions, 'not everything moved');
      await page.getByRole('button', { name: '이름 바꾸기' }).click();
      await dialog.getByLabel('새 이름').fill(other.name);
      await dialog.getByRole('alert').filter({ hasText: '되돌릴 수 없습니다' }).waitFor();
      await shot('project-merge');
      await dialog.getByRole('button', { name: `‘${other.name}’ 에 합치기` }).click();
      await page.waitForURL(`**/projects/${encodeURIComponent(other.name)}`);
      await page.locator('.session').first().waitFor();
      const merged = await projectApi(other.name);
      assert(merged.project.sessions === other.sessions + small.sessions, `sessions after merge: ${merged.project.sessions}`);
      await page.goto(`${BASE}/journal`);
      await page.locator('article.card .head .chip.project').first().waitFor();
      const chip = page.locator('article.card .head .chip.project').first();
      const pname = (await chip.innerText()).trim();
      await chip.click();
      await page.waitForURL(`**/projects/${encodeURIComponent(pname)}`);
      await page.goto(`${BASE}/projects/~none`);
      await page.locator('h1.view-title', { hasText: '프로젝트 없음' }).waitFor();
      return `${small.name} -> ${renamed} -> merged into ${other.name}`;
    });
  }

  if (wants('theme')) {
    await step('theme: the manual switch overrides the system setting on every screen', async () => {
      await page.goto(`${BASE}/journal`);
      await page.locator('article.card').first().waitFor();
      await page.getByRole('button', { name: '테마: 어둡게' }).click();
      assert((await page.evaluate(() => document.documentElement.dataset.theme)) === 'dark', 'data-theme is not dark');
      const bg = async () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
      const dark = await bg();
      await page.goto(`${BASE}/gantt`);
      await page.locator('.wx-bar').first().waitFor();
      assert((await page.locator('.wx-willow-dark-theme').count()) > 0, 'the gantt did not switch to its dark skin');
      await page.goto(`${BASE}/timetable`);
      await page.locator('.ec-event').first().waitFor();
      const calBg = await page.locator('.ec').evaluate((el) => getComputedStyle(el).getPropertyValue('--ec-bg-color'));
      await page.getByRole('button', { name: '테마: 시스템 설정 따름' }).click();
      const light = await bg();
      assert(dark !== light, `background did not change (${dark})`);
      return `body ${dark} vs ${light}, calendar bg var ${calBg.trim()}`;
    });
  }

  if (wants('session')) {
    await step('session: reload keeps the login, logout ends it, login works again', async () => {
      await page.goto(`${BASE}/journal`);
      await page.locator('article.card').first().waitFor();
      await page.reload();
      await page.locator('article.card').first().waitFor();
      await page.getByRole('button', { name: '로그아웃' }).click();
      await page.waitForURL('**/login**');
      const res = await context.request.get(`${BASE}/api/v1/me`);
      assert(res.status() === 401, `after logout /me answered ${res.status()}`);
      await expecting([[401, /\/api\/v1\/me$/]], async () => {
        await page.goto(`${BASE}/gantt`);
        await page.waitForURL(/\/login\?next=/);
      });
      await page.getByLabel('아이디').fill(USER);
      await page.getByLabel('비밀번호').fill(PASSWORD);
      await page.getByRole('button', { name: '로그인' }).click();
      await page.waitForURL(/\/gantt/);
      await page.locator('.wx-bar').first().waitFor();
      return 'returned to the page asked for before login';
    });

    await step('narrow window: the rail collapses and the journal stays readable', async () => {
      await page.setViewportSize({ width: 760, height: 900 });
      await page.goto(`${BASE}/journal`);
      await page.locator('article.card').first().waitFor();
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      assert(overflow <= 0, `the page scrolls sideways by ${overflow}px`);
      await shot('journal-narrow');
      await page.setViewportSize({ width: 1440, height: 900 });
    });
  }
} catch (e) {
  record('script', false, String(e?.stack ?? e));
} finally {
  await browser?.close();
}

const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} steps passed`);
if (problems.length) {
  console.log(`\nbrowser problems (${problems.length}):`);
  for (const p of [...new Set(problems)]) console.log(`  ${p}`);
} else {
  console.log('no console errors, page errors, unexpected HTTP errors, failed or external requests');
}
console.log(`screenshots: ${outDir}/real-*.png`);
process.exit(failed.length || problems.length ? 1 : 0);
