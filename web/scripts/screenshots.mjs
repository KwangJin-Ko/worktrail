// Loads every screen against the mock API (production build served by `vite preview`), checks for
// console errors, exercises the main interactions and saves screenshots.
//
//   npm run build && npm run shots
//
// Environment:
//   WORKTRAIL_SHOT_DIR       output folder (default ../docs/screenshots)
//   WORKTRAIL_SHOT_PORT      port for the preview server (default 4319)
// On a machine without Chromium's system libraries or without any fonts (a bare server), point
// LD_LIBRARY_PATH at unpacked libraries and FONTCONFIG_FILE at a fonts.conf that lists a folder with
// a Korean font. The app itself never downloads fonts.
import { spawn } from 'node:child_process';
import { mkdir } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const here = dirname(fileURLToPath(import.meta.url));
const webDir = resolve(here, '..');
const outDir = resolve(process.env.WORKTRAIL_SHOT_DIR ?? join(webDir, '..', 'docs', 'screenshots'));
const PORT = Number(process.env.WORKTRAIL_SHOT_PORT ?? 4319);
const BASE = `http://127.0.0.1:${PORT}`;

const results = [];
const problems = [];
const record = (name, ok, detail = '') => {
  results.push({ name, ok, detail });
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${name}${detail ? ` - ${detail}` : ''}`);
};

async function waitForServer(url, ms = 20000) {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    try {
      const res = await fetch(url);
      if (res.ok) return;
    } catch {
      /* not up yet */
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`server did not start at ${url}`);
}

const server = spawn(
  process.execPath,
  [join(webDir, 'node_modules', 'vite', 'bin', 'vite.js'), 'preview', '--port', String(PORT), '--strictPort', '--host', '127.0.0.1'],
  { cwd: webDir, env: { ...process.env, WORKTRAIL_MOCK: '1' }, stdio: ['ignore', 'pipe', 'pipe'] },
);
let serverLog = '';
server.stdout.on('data', (d) => (serverLog += d));
server.stderr.on('data', (d) => (serverLog += d));

let browser;
try {
  await waitForServer(`${BASE}/`);
  await mkdir(outDir, { recursive: true });
  browser = await chromium.launch();
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, locale: 'ko-KR', timezoneId: 'Asia/Seoul', colorScheme: 'light' });

  const page = await context.newPage();
  const requests = [];
  let expect409 = false;
  let expect500 = false;
  let expect404 = false;
  page.on('console', (msg) => {
    if (msg.type() !== 'error') return;
    const text = msg.text();
    // The very first /me probe answers 401 before login; the browser logs that as an error by itself.
    if (/401 \(Unauthorized\)/.test(text)) return;
    // The cycle check is expected to answer 409; the browser logs every 4xx response.
    if (expect409 && /409 \(Conflict\)/.test(text)) return;
    // The board's rollback step makes one PATCH fail on purpose.
    if (expect500 && /500 \(Internal Server Error\)/.test(text)) return;
    if (expect404 && /404 \(Not Found\)/.test(text)) return;
    problems.push(`console: ${text}`);
  });
  page.on('pageerror', (err) => problems.push(`pageerror: ${err.message}`));
  page.on('request', (req) => {
    const url = new URL(req.url());
    if (url.pathname.startsWith('/api/')) requests.push({ method: req.method(), path: url.pathname + url.search, headers: req.headers(), body: req.postData() });
    else if (url.origin !== BASE) problems.push(`external request: ${req.url()}`);
  });
  page.on('requestfailed', (req) => {
    const why = req.failure()?.errorText ?? '';
    // A GET cut off by a navigation or by the UI itself (AbortController) is not a failure.
    if (why === 'net::ERR_ABORTED' && req.method() === 'GET') return;
    problems.push(`requestfailed: ${req.method()} ${req.url()} ${why}`);
  });

  const shot = async (name) => {
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(250);
    await page.screenshot({ path: join(outDir, `mock-${name}.png`) });
  };
  const since = (mark, method, re) => requests.slice(mark).filter((r) => r.method === method && re.test(r.path));
  const step = async (name, fn) => {
    try {
      const detail = await fn();
      record(name, true, detail ?? '');
    } catch (e) {
      record(name, false, String(e?.message ?? e).split('\n')[0]);
    }
  };

  // ---- login ----
  await step('redirects to /login without a session', async () => {
    await page.goto(`${BASE}/journal`);
    await page.waitForURL('**/login');
    await page.getByLabel('아이디').waitFor();
  });
  await step('login shows an error for a wrong password', async () => {
    await page.getByLabel('아이디').fill('owner');
    await page.getByLabel('비밀번호').fill('wrong');
    await page.getByRole('button', { name: '로그인' }).click();
    await page.getByRole('alert').filter({ hasText: '맞지 않습니다' }).waitFor();
    await shot('login');
  });
  await step('login succeeds and lands on the journal', async () => {
    await page.getByLabel('비밀번호').fill('workspace-mock');
    await page.getByRole('button', { name: '로그인' }).click();
    await page.waitForURL('**/journal');
    await page.locator('article.card').first().waitFor();
  });

  // ---- journal ----
  const openCard = async (card) => {
    if ((await card.locator('.head').getAttribute('aria-expanded')) !== 'true') await card.locator('.head').click();
    await card.locator('.detail').waitFor();
  };
  await step('journal: compact cards, month strip, trivial hidden', async () => {
    await page.locator('article.card .head').first().waitFor();
    const cards = await page.locator('article.card').count();
    const open = await page.locator('article.card.open').count();
    const strip = await page.locator('nav.strip ol li').count();
    const heights = await page.locator('article.card').evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().height)));
    await shot('journal');
    if (cards !== 3) throw new Error(`expected 3 visible cards, saw ${cards}`);
    if (open !== 0) throw new Error(`${open} cards are open on a first visit`);
    if (heights.some((h) => h > 96)) throw new Error(`collapsed cards are ${heights.join('/')}px tall`);
    return `${cards} cards (${heights.join('/')}px), ${strip} day cells`;
  });
  await step('journal: a card opens by keyboard; expand all is remembered', async () => {
    const head = page.locator('article.card .head').first();
    await head.focus();
    await page.keyboard.press('Enter');
    await page.locator('article.card').first().locator('.md h2').first().waitFor();
    await page.keyboard.press('Enter');
    await page.locator('article.card.open').waitFor({ state: 'detached' });
    await page.getByRole('button', { name: '모두 펼치기' }).click();
    if ((await page.locator('article.card.open').count()) !== 3) throw new Error('not every card opened');
    await page.reload();
    await page.locator('article.card.open .md').first().waitFor();
    if ((await page.locator('article.card.open').count()) !== 3) throw new Error('the choice was not remembered');
    await shot('journal-expanded');
    await page.getByRole('button', { name: '모두 접기' }).click();
    if ((await page.locator('article.card.open').count()) !== 0) throw new Error('cards did not collapse');
  });
  await step('journal: facts panel opens', async () => {
    const card = page.locator('article.card').first();
    await openCard(card);
    await card.locator('summary').click();
    await card.locator('.facts').waitFor();
    await card.scrollIntoViewIfNeeded();
    await shot('journal-facts');
    return `${await card.locator('.facts .line').count()} fact lines`;
  });
  await step('journal: trivial toggle shows the hidden entry', async () => {
    await page.getByRole('button', { name: /사소한 세션 1개 보기/ }).click();
    const cards = await page.locator('article.card').count();
    if (cards !== 4) throw new Error(`expected 4 cards, saw ${cards}`);
    await page.getByRole('button', { name: /사소한 세션 1개 숨기기/ }).click();
  });
  await step('journal: merge pending narrative', async () => {
    const mark = requests.length;
    const card = page.locator('article.card').filter({ hasText: '새 활동' }).first();
    await openCard(card);
    await card.getByRole('button', { name: '내용 보기' }).click();
    await card.scrollIntoViewIfNeeded();
    await shot('journal-pending');
    await card.getByRole('button', { name: '합치기' }).click();
    await page.locator('.pending').waitFor({ state: 'detached' });
    if (since(mark, 'POST', /merge-pending$/).length !== 1) throw new Error('no merge-pending request');
  });
  await step('journal: opening the editor and saving untouched sends nothing', async () => {
    const mark = requests.length;
    const card = page.locator('article.card').first();
    await openCard(card);
    await card.getByRole('button', { name: '편집' }).click();
    await card.locator('.ws-prose').waitFor();
    await card.locator('.ws-prose').click();
    await card.getByRole('button', { name: '저장', exact: true }).click();
    await card.locator('.ws-prose').waitFor({ state: 'detached' });
    const writes = requests.slice(mark).filter((r) => r.method !== 'GET');
    if (writes.length) throw new Error(`writes: ${writes.map((r) => `${r.method} ${r.path}`)}`);
  });
  await step('journal: edit body in the WYSIWYG editor and save (PATCH with If-Match)', async () => {
    const mark = requests.length;
    const card = page.locator('article.card').first();
    await card.scrollIntoViewIfNeeded();
    await card.getByRole('button', { name: '편집' }).click();
    await card.locator('.ws-prose h2').first().waitFor();
    await card.locator('.ws-prose').click();
    await page.keyboard.press('Control+End');
    await page.keyboard.press('Enter');
    await page.keyboard.type('스크린샷 점검에서 덧붙인 줄');
    await shot('journal-edit');
    await card.getByRole('button', { name: '저장', exact: true }).click();
    await card.locator('.ws-prose').waitFor({ state: 'detached' });
    const patches = since(mark, 'PATCH', /\/items\//);
    if (patches.length !== 1) throw new Error(`expected 1 PATCH, saw ${patches.length}`);
    if (!patches[0].headers['if-match']) throw new Error('PATCH had no If-Match');
    if (!/- 스크린샷 점검에서 덧붙인 줄/.test(patches[0].body ?? '')) throw new Error('PATCH body misses the typed list line');
    await card.getByText('직접 수정').waitFor();
    return 'If-Match sent, marker switched to 직접 수정';
  });
  await step('journal: properties panel edits tags and links a task; time is saved on blur only', async () => {
    const mark = requests.length;
    const card = page.locator('article.card').first();
    await openCard(card);
    const trigger = card.getByRole('button', { name: '속성' });
    await trigger.click();
    const panel = page.locator('aside.panel');
    await panel.getByLabel('제목').waitFor();
    await panel.locator('#prop-tags').fill('점검');
    await page.keyboard.press('Enter');
    await panel.locator('.chip.tag', { hasText: '점검' }).waitFor();
    await panel.getByLabel('연결 태스크').selectOption({ label: '일지 화면' });
    await page.waitForTimeout(300);
    await shot('journal-properties');
    if (since(mark, 'PATCH', /\/items\//).length < 1) throw new Error('tag change was not saved');
    if (since(mark, 'PUT', /\/links$/).length !== 1) throw new Error('link was not saved');
    const timeMark = requests.length;
    const end = panel.locator('#prop-end');
    const value = await end.inputValue();
    await end.fill(value.replace(/\d$/, (d) => String((Number(d) + 1) % 10)));
    await page.waitForTimeout(300);
    if (since(timeMark, 'PATCH', /\/items\//).length !== 0) throw new Error('the time was saved while it was being typed');
    await end.blur();
    await page.waitForTimeout(300);
    const sent = since(timeMark, 'PATCH', /\/items\//);
    if (sent.length !== 1 || /"end_at":null/.test(sent[0].body ?? '')) throw new Error(`time edit sent ${sent.map((p) => p.body)}`);
    await panel.focus();
    await page.keyboard.press('Escape');
    await panel.waitFor({ state: 'detached' });
    if (!(await trigger.evaluate((el) => el === document.activeElement))) throw new Error('focus did not return to the 속성 button');
  });
  await step('journal: revision history lists the edits', async () => {
    const card = page.locator('article.card').first();
    await openCard(card);
    await card.getByRole('button', { name: '이력' }).click();
    await page.locator('dialog .list button').first().waitFor();
    const n = await page.locator('dialog .list button').count();
    await shot('journal-revisions');
    await page.keyboard.press('Escape');
    if (n < 2) throw new Error(`expected at least 2 revisions, saw ${n}`);
    return `${n} revisions`;
  });
  await step('journal: a manual entry is created on its first save, not when the form opens', async () => {
    const mark = requests.length;
    const before = await page.locator('article.card').count();
    await page.getByRole('button', { name: '직접 작성' }).first().click();
    await page.locator('article.card.new .title-input').waitFor();
    await page.keyboard.press('Escape');
    await page.locator('article.card.new').waitFor({ state: 'detached' });
    if (requests.slice(mark).some((r) => r.method !== 'GET')) throw new Error('a cancelled draft wrote to the server');
    if ((await page.locator('article.card').count()) !== before) throw new Error('a cancelled draft left a card');
    await page.getByRole('button', { name: '직접 작성' }).first().click();
    await page.locator('article.card.new .title-input').fill('점검용 칸');
    await page.locator('article.card.new .ws-prose').click();
    await page.keyboard.type('# 제목');
    await page.keyboard.press('Enter');
    await page.keyboard.type('- [ ] 할 일');
    await page.locator('article.card.new .ws-prose h1').waitFor();
    await page.keyboard.press('Control+Enter');
    await page.locator('article.card .title', { hasText: '점검용 칸' }).waitFor();
    const posts = since(mark, 'POST', /\/items$/);
    if (posts.length !== 1) throw new Error(`expected 1 POST, saw ${posts.length}`);
    if (JSON.parse(posts[0].body).body_md !== '# 제목\n\n- [ ] 할 일\n') throw new Error(`body sent: ${posts[0].body}`);
    return '0 requests on cancel, 1 POST on save';
  });
  await step('journal: day note edits in place and saves on blur', async () => {
    const mark = requests.length;
    const note = page.locator('.daynote .ws-prose');
    await page.locator('.daynote-read').click(); // shown as text until it is touched
    await note.waitFor();
    await page.locator('h1.view-title').click();
    await page.waitForTimeout(300);
    if (requests.slice(mark).some((r) => r.method !== 'GET')) throw new Error('focusing the day note wrote something');
    await note.click();
    await page.keyboard.press('Control+End');
    await page.keyboard.type(' **점검**');
    await note.locator('strong', { hasText: '점검' }).waitFor();
    await page.locator('h1.view-title').click();
    await page.waitForTimeout(400);
    const writes = requests.slice(mark).filter((r) => r.method !== 'GET');
    if (writes.length !== 1 || !/\*\*점검\*\*/.test(writes[0].body ?? '')) throw new Error(`day note writes: ${writes.map((r) => `${r.method} ${r.body}`)}`);
  });
  await step('journal: empty day', async () => {
    await page.goto(`${BASE}/journal/2020-01-01`);
    await page.getByText('이 날의 일지가 비어 있습니다').waitFor();
    await shot('journal-empty');
  });
  await step('journal: previous day with entries', async () => {
    await page.goto(`${BASE}/journal`);
    await page.locator('article.card').first().waitFor();
    await page.getByRole('button', { name: '기록이 있는 이전 날' }).click();
    await page.getByText('item 테이블 스키마와 FTS5 트리거').waitFor();
  });

  // ---- pages ----
  const prose = page.locator('.doc-editor .ws-prose');
  const modeButton = (name) => page.locator('.doc-editor .bar').getByRole('button', { name, exact: true });
  await step('pages: tree and the WYSIWYG editor, no separate preview', async () => {
    const mark = requests.length;
    await page.goto(`${BASE}/pages`);
    await page.getByText('문서를 고르세요').waitFor();
    await page.locator('.tree a', { hasText: 'workspace 로드맵' }).click();
    await prose.locator('h1').waitFor();
    const missing = await prose.locator('a.wikilink.missing').count();
    await prose.click();
    await page.waitForTimeout(1300);
    await shot('pages');
    if (missing !== 1) throw new Error(`expected 1 missing wiki link, saw ${missing}`);
    if (await page.locator('.doc-editor .preview').count()) throw new Error('a preview pane is shown next to the WYSIWYG editor');
    if (requests.slice(mark).some((r) => r.method !== 'GET')) throw new Error('opening and clicking a page wrote to the server');
    return 'rendered in place, 1 missing wiki link flagged, 0 writes';
  });
  await step('pages: 바로 보기 and 원문 show the same Markdown', async () => {
    const mark = requests.length;
    const stored = await page.evaluate(async () => {
      const id = location.pathname.split('/').pop();
      return (await (await fetch(`/api/v1/items/${id}`)).json()).item.body_md;
    });
    await modeButton('원문').click();
    await page.locator('.doc-editor .cm-content').waitFor();
    const cm = await page.locator('.doc-editor .cm-content').evaluate((el) => [...el.querySelectorAll('.cm-line')].map((l) => l.textContent).join('\n'));
    if (cm !== stored) throw new Error('원문 differs from the stored body');
    await shot('pages-source');
    await modeButton('바로 보기').click();
    await prose.locator('h1').waitFor();
    await page.waitForTimeout(1200);
    if (requests.slice(mark).some((r) => r.method !== 'GET')) throw new Error('switching modes wrote to the server');
    return `${stored.length} chars`;
  });
  await step('pages: typing Markdown autosaves with If-Match and keeps the rest of the body', async () => {
    const mark = requests.length;
    const before = await page.evaluate(async () => {
      const id = location.pathname.split('/').pop();
      return (await (await fetch(`/api/v1/items/${id}`)).json()).item.body_md;
    });
    await prose.click();
    await page.keyboard.press('Control+End');
    await page.keyboard.press('Enter');
    await page.keyboard.type('## 점검');
    await page.keyboard.press('Enter');
    await page.keyboard.type('한글 입력 점검: **자동 저장** [[검색 설계]]');
    await prose.locator('h2', { hasText: '점검' }).waitFor();
    await prose.locator('strong', { hasText: '자동 저장' }).waitFor();
    await page.locator('.save.saved').waitFor({ timeout: 5000 });
    const patches = since(mark, 'PATCH', /\/items\//);
    if (patches.length < 1 || !patches.every((p) => p.headers['if-match'])) throw new Error('autosave PATCH missing or without If-Match');
    const sent = JSON.parse(patches.at(-1).body).body_md;
    const head = before.replace(/\n+$/, '');
    if (!sent.startsWith(head)) throw new Error('the part of the body that was not edited changed');
    const tail = sent.slice(head.length);
    if (!/^\n\n## 점검\n\n한글 입력 점검: \*\*자동 저장\*\* \[\[검색 설계\]\]\n?$/.test(tail)) throw new Error(`appended text: ${JSON.stringify(tail)}`);
    return `${patches.length} PATCH, old body untouched`;
  });
  await step('pages: wiki link opens the linked page', async () => {
    await prose.locator('a.wikilink', { hasText: '검색 설계' }).first().click();
    await page.waitForFunction(() => document.querySelector('input.title')?.value === '검색 설계');
    await page.waitForURL(/\/pages\/01/);
  });
  await step('pages: textarea fallback mode', async () => {
    await modeButton('기본 입력창').click();
    await page.locator('textarea.plain').waitFor();
    await page.locator('textarea.plain').press('Control+End');
    await page.locator('textarea.plain').pressSequentially('\n기본 입력창에서 쓴 줄');
    await page.locator('.save.saved').waitFor({ timeout: 5000 });
    await shot('pages-textarea');
    await modeButton('바로 보기').click();
    await prose.waitFor();
  });
  await step('pages: create, rename and nest a page', async () => {
    const mark = requests.length;
    await page.getByRole('button', { name: '새 문서' }).click();
    await page.waitForFunction(() => document.activeElement?.classList.contains('title'));
    await page.keyboard.type('점검용 문서');
    await page.locator('.save.saved').waitFor({ timeout: 5000 });
    await page.locator('.tree a', { hasText: '점검용 문서' }).waitFor();
    await page.getByLabel('상위 문서').selectOption({ label: '회의록' });
    await page.waitForTimeout(300);
    const moved = since(mark, 'PATCH', /\/items\//).some((r) => /"parent_id":"01/.test(r.body ?? ''));
    if (!moved) throw new Error('parent_id was not saved');
    if (since(mark, 'POST', /\/items$/).length !== 1) throw new Error('no POST /items');
  });
  await step('pages: delete with undo', async () => {
    const mark = requests.length;
    const row = page.locator('.tree li.node', { hasText: '점검용 문서' });
    await row.hover();
    await row.getByRole('button', { name: /삭제/ }).click();
    await page.getByText('삭제했습니다').waitFor();
    if (since(mark, 'DELETE', /\/items\//).length !== 1) throw new Error('no DELETE');
    await page.getByRole('button', { name: '되돌리기' }).click();
    await page.locator('.tree a', { hasText: '점검용 문서' }).waitFor();
  });
  await step('pages: missing wiki target offers to create', async () => {
    await page.goto(`${BASE}/pages?title=${encodeURIComponent('백업 정책')}`);
    await page.getByText('‘백업 정책’ 문서가 아직 없습니다').waitFor();
  });

  // ---- timetable ----
  await step('timetable: week grid with planned and actual events', async () => {
    // Anchored on the journal date of the mock (see the same step in screenshots-real.mjs).
    const today = await page.evaluate(async () => (await (await fetch('/api/v1/me')).json()).today);
    await page.goto(`${BASE}/timetable?date=${today}`);
    await page.locator('.ec-event.ws-plan').first().waitFor();
    const plan = await page.locator('.ec-event.ws-plan').count();
    const actual = await page.locator('.ec-event.ws-actual').count();
    await shot('timetable-week');
    if (plan < 4 || actual < 3) throw new Error(`plan ${plan}, actual ${actual}`);
    return `${plan} planned, ${actual} actual`;
  });
  await step('timetable: day view', async () => {
    await page.getByRole('button', { name: '일', exact: true }).click();
    await page.waitForTimeout(400);
    await page.locator('.ec-event.ws-plan').first().waitFor();
    await shot('timetable-day');
  });
  await step('timetable: drag a planned block (PATCH start_at/end_at)', async () => {
    const mark = requests.length;
    const ev = page.locator('.ec-event.ws-plan', { hasText: '주간 정리' });
    const box = await ev.boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + 8);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2, box.y + 30, { steps: 4 });
    await page.mouse.move(box.x + box.width / 2, box.y + 8 + 44, { steps: 6 });
    await page.mouse.up();
    await page.waitForTimeout(500);
    const patches = since(mark, 'PATCH', /\/items\//);
    if (patches.length !== 1) throw new Error(`expected 1 PATCH, saw ${patches.length}`);
    return patches[0].body;
  });
  await step('timetable: actual spans cannot be dragged', async () => {
    const mark = requests.length;
    const ev = page.locator('.ec-event.ws-actual').first();
    const box = await ev.boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + 8);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2, box.y + 60, { steps: 6 });
    await page.mouse.up();
    await page.waitForTimeout(300);
    if (since(mark, 'PATCH', /\/items\//).length !== 0) throw new Error('an actual span was moved');
    await page.keyboard.press('Escape');
  });
  await step('timetable: drag-select creates a block and opens the panel', async () => {
    const mark = requests.length;
    if (await page.locator('aside.panel').count()) await page.getByRole('button', { name: '속성 닫기' }).click();
    const grid = await page.locator('.ec-body').boundingBox();
    const x = grid.x + grid.width * 0.75;
    const y = grid.y + grid.height - 120;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x, y + 20, { steps: 3 });
    await page.mouse.move(x, y + 66, { steps: 5 });
    await page.mouse.up();
    await page.locator('aside.panel').getByLabel('제목').waitFor();
    const posts = since(mark, 'POST', /\/items$/);
    if (posts.length !== 1 || !/"kind":"block"/.test(posts[0].body ?? '')) throw new Error('no block was created');
    await shot('timetable-new-block');
    await page.getByRole('button', { name: '속성 닫기' }).click();
    return posts[0].body;
  });
  await step('timetable: clicking an actual span opens the entry', async () => {
    await page.locator('.ec-event.ws-actual').first().click();
    await page.locator('aside.panel').getByText('Claude Code').waitFor();
    await page.getByRole('button', { name: '속성 닫기' }).click();
  });

  // ---- gantt ----
  await step('gantt: chart, links and unscheduled list', async () => {
    await page.goto(`${BASE}/gantt`);
    await page.locator('.wx-bar').first().waitFor();
    const bars = await page.locator('.wx-bar').count();
    const unscheduled = await page.locator('.unsched li').count();
    await shot('gantt');
    if (bars < 6) throw new Error(`expected 6 bars, saw ${bars}`);
    if (unscheduled !== 2) throw new Error(`expected 2 unscheduled, saw ${unscheduled}`);
    return `${bars} bars, ${unscheduled} unscheduled`;
  });
  await step('gantt: selecting a task shows actual time and sessions', async () => {
    await page.locator('.wx-bar', { hasText: '일지 화면' }).click();
    await page.locator('.detail .sessions li').first().waitFor();
    await shot('gantt-selected');
  });
  await step('gantt: drag a bar (PATCH start_at/end_at)', async () => {
    const mark = requests.length;
    const bar = page.locator('.wx-bar', { hasText: 'M3 자동 서술' });
    await bar.scrollIntoViewIfNeeded();
    const box = await bar.boundingBox();
    const y = box.y + box.height / 2;
    await page.mouse.move(box.x + box.width / 2, y);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2 + 20, y, { steps: 4 });
    await page.mouse.move(box.x + box.width / 2 + 68, y, { steps: 6 });
    await page.mouse.up();
    await page.waitForTimeout(600);
    const patches = since(mark, 'PATCH', /\/items\//);
    if (patches.length !== 1) throw new Error(`expected 1 PATCH, saw ${patches.length}`);
    return patches[0].body;
  });
  await step('gantt: a cyclic dependency is refused with a message', async () => {
    const mark = requests.length;
    expect409 = true;
    await page.locator('.wx-bar', { hasText: '스키마와 마이그레이션' }).dblclick();
    const panel = page.locator('aside.panel');
    await panel.getByLabel('선행 태스크 추가').selectOption({ label: '일지 화면' });
    await panel.getByRole('button', { name: '추가' }).click();
    await panel.getByRole('alert').filter({ hasText: '순환 의존' }).waitFor();
    await shot('gantt-cycle');
    if (since(mark, 'PUT', /\/links$/).length !== 1) throw new Error('no PUT /links');
    await panel.getByRole('button', { name: '속성 닫기' }).click();
    expect409 = false;
  });
  await step('gantt: add and remove a dependency from the panel', async () => {
    const mark = requests.length;
    await page.locator('.wx-bar', { hasText: '한국어 검색' }).dblclick();
    const panel = page.locator('aside.panel');
    await panel.getByLabel('선행 태스크 추가').selectOption({ label: '수집 엔드포인트와 접기' });
    await panel.getByRole('button', { name: '추가' }).click();
    await panel.locator('.deps li', { hasText: '수집 엔드포인트와 접기' }).waitFor();
    await panel.getByRole('button', { name: /수집 엔드포인트와 접기 연결 끊기/ }).click();
    await panel.locator('.deps li', { hasText: '수집 엔드포인트와 접기' }).waitFor({ state: 'detached' });
    if (since(mark, 'PUT', /\/links$/).length !== 1 || since(mark, 'DELETE', /\/links\?/).length !== 1) throw new Error('link requests missing');
    await panel.getByRole('button', { name: '속성 닫기' }).click();
  });
  await step('gantt: unscheduled task opens the task form', async () => {
    await page.locator('.unsched button', { hasText: '백업 복구 연습' }).click();
    const panel = page.locator('aside.panel');
    await panel.getByLabel('상태').waitFor();
    await shot('gantt-task-form');
    await panel.getByRole('button', { name: '속성 닫기' }).click();
  });

  // ---- search ----
  await step('search: grouped results with highlights', async () => {
    await page.goto(`${BASE}/search?q=${encodeURIComponent('회의')}`);
    await page.locator('.day mark').first().waitFor();
    const marks = await page.locator('.day mark').count();
    const groups = await page.locator('section.day').count();
    await shot('search');
    return `${groups} day groups, ${marks} highlights`;
  });
  await step('search: filter chip narrows and updates the URL', async () => {
    await page.getByRole('button', { name: '문서', exact: true }).click();
    await page.waitForURL(/kind=page/);
    await page.waitForTimeout(400);
    const kinds = await page.locator('.row-link .kind').allInnerTexts();
    if (kinds.length === 0 || kinds.some((k) => k !== '문서')) throw new Error(`kinds: ${kinds.join(',')}`);
  });
  await step('search: no results state', async () => {
    await page.getByLabel('검색어', { exact: true }).fill('없는낱말zzz');
    await page.getByText('맞는 항목이 없습니다').waitFor();
    await shot('search-empty');
  });
  await step('search: result opens the item in its view', async () => {
    await page.goto(`${BASE}/search?q=${encodeURIComponent('접는 로직')}`);
    await page.locator('.row-link').first().click();
    await page.waitForURL(/\/journal\/\d{4}-\d{2}-\d{2}\?item=/);
    await page.locator('article.card.highlighted').waitFor();
  });
  await step('palette: Ctrl+K from another view, Enter opens', async () => {
    await page.goto(`${BASE}/gantt`);
    await page.locator('.wx-bar').first().waitFor();
    await page.keyboard.press('Control+k');
    await page.getByLabel('검색어', { exact: true }).fill('검색 설계');
    await page.locator('dialog .row-link').first().waitFor();
    await shot('palette');
    await page.keyboard.press('Enter');
    await page.waitForURL(/\/pages\/01/);
  });

  // ---- board ----
  const STATES = ['todo', 'doing', 'done', 'cancelled'];
  const col = (st) => page.locator(`[data-col="${st}"]`);
  const bcard = (title) => page.locator('.bcard', { hasText: title });
  const colTitles = (st) => col(st).locator('.bcard .title').allInnerTexts();
  const boardApi = async (qs = '') => (await page.request.get(`${BASE}/api/v1/board${qs}`)).json();
  const apiTitles = async (st, qs = '') => (await boardApi(qs)).columns[st].map((c) => c.title);
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  /** The board must show each column in the order the server keeps. */
  const orderMatches = async (st) => {
    const dom = await colTitles(st);
    const api = await apiTitles(st);
    if (!same(dom, api)) throw new Error(`${st}: screen ${JSON.stringify(dom)} vs server ${JSON.stringify(api)}`);
    return dom;
  };
  /** Drag a card with the mouse and drop it at a point of the page. */
  const dragCardTo = async (title, point) => {
    const box = await bcard(title).first().boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + 12);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width / 2 + 10, box.y + 22, { steps: 3 });
    const { x, y } = await point();
    await page.mouse.move(x, y, { steps: 12 });
    await page.mouse.move(x, y + 1);
    return { x, y };
  };
  const above = (title) => async () => {
    const b = await bcard(title).first().boundingBox();
    return { x: b.x + b.width / 2, y: b.y + 5 };
  };
  const bottomOf = (st) => async () => {
    const b = await col(st).boundingBox();
    return { x: b.x + b.width / 2, y: b.y + b.height - 12 };
  };
  const lastPatch = (mark) => {
    const list = since(mark, 'PATCH', /\/items\//);
    return list.length ? JSON.parse(list[list.length - 1].body) : null;
  };

  await step('board: nav entry opens four columns with counts; 취소 starts collapsed', async () => {
    await page.getByRole('link', { name: '보드' }).click();
    await page.waitForURL('**/board');
    await col('todo').locator('.bcard').first().waitFor();
    const api = await boardApi();
    for (const st of ['todo', 'doing', 'done']) await orderMatches(st);
    if ((await col('cancelled').getAttribute('class')).includes('collapsed') !== true) throw new Error('취소 is not collapsed');
    if ((await col('cancelled').locator('.count').innerText()).trim() !== String(api.counts.cancelled)) throw new Error('collapsed count');
    const doneHead = (await col('done').locator('.col-head .count').innerText()).replace(/\s*\/\s*/, ' / ').trim();
    if (doneHead !== `${api.columns.done.length} / ${api.counts.done}`) throw new Error(`done head says ${doneHead}`);
    // The state is not a tag: no card carries a state word as a tag chip.
    const chips = await page.locator('.bcard .chip.tag').allInnerTexts();
    if (chips.some((c) => ['대기', '진행 중', '완료', '취소'].includes(c.trim()))) throw new Error('a state shows up as a tag');
    await shot('board');
    return STATES.map((st) => `${st} ${api.columns[st].length}/${api.counts[st]}`).join(', ');
  });
  await step('board: quick-add a task at the top of a column (one POST)', async () => {
    const mark = requests.length;
    await page.getByRole('button', { name: '대기 열에 할 일 추가' }).click();
    await page.keyboard.type('보드에서 만든 할 일');
    await shot('board-add');
    await page.keyboard.press('Enter');
    await bcard('보드에서 만든 할 일').waitFor();
    await page.keyboard.press('Escape');
    const posts = since(mark, 'POST', /\/items$/);
    if (posts.length !== 1) throw new Error(`${posts.length} POSTs`);
    const body = JSON.parse(posts[0].body);
    if (body.kind !== 'task' || body.status !== 'todo' || body.title !== '보드에서 만든 할 일') throw new Error(posts[0].body);
    const order = await orderMatches('todo');
    if (order[0] !== '보드에서 만든 할 일') throw new Error(`not on top: ${order.join(' | ')}`);
    return posts[0].body;
  });
  await step('board: drag a card to another column, between two cards (one PATCH: work_state + sort_key)', async () => {
    const mark = requests.length;
    const doing = await colTitles('doing');
    await dragCardTo('보드에서 만든 할 일', above(doing[1]));
    await page.locator('.drop-line').waitFor();
    await page.locator('.drag-ghost').waitFor();
    await shot('board-drag');
    await page.mouse.up();
    await col('doing').locator('.bcard', { hasText: '보드에서 만든 할 일' }).waitFor();
    await page.waitForTimeout(150);
    // One PATCH carries the state. (The sample tasks and pages share sort_key values, so landing
    // between two equal keys also numbers the cards above; those PATCHes carry sort_key only.)
    const patches = since(mark, 'PATCH', /\/items\//);
    const bodies = patches.map((r) => JSON.parse(r.body));
    const moves = bodies.filter((b) => 'work_state' in b);
    if (moves.length !== 1 || moves[0].work_state !== 'doing' || typeof moves[0].sort_key !== 'number') throw new Error(patches.map((r) => r.body).join(' '));
    if (bodies.some((b) => !('work_state' in b) && !same(Object.keys(b), ['sort_key']))) throw new Error(patches.map((r) => r.body).join(' '));
    if (patches.some((r) => r.headers['if-match'])) throw new Error('a move must not send If-Match');
    const order = await orderMatches('doing');
    if (order[1] !== '보드에서 만든 할 일') throw new Error(`landed at ${order.indexOf('보드에서 만든 할 일')}: ${order.join(' | ')}`);
    if (page.url() !== `${BASE}/board`) throw new Error(`the drag navigated to ${page.url()}`);
    return `${patches.length} PATCH: ${patches.map((r) => r.body).join(' ')}`;
  });
  await step('board: reorder inside a column, also below cards that had no sort_key', async () => {
    let mark = requests.length;
    const before = await colTitles('doing');
    await dragCardTo('보드에서 만든 할 일', above(before[0]));
    await page.mouse.up();
    await page.waitForTimeout(200);
    let order = await orderMatches('doing');
    if (order[0] !== '보드에서 만든 할 일') throw new Error(`top: ${order.join(' | ')}`);
    const first = since(mark, 'PATCH', /\/items\//);
    if (first.length !== 1 || 'work_state' in JSON.parse(first[0].body)) throw new Error(`reorder sent ${first.map((r) => r.body).join(' ')}`);
    // To the very end: the last card of this column has no key, so it gets numbered too.
    mark = requests.length;
    await dragCardTo('보드에서 만든 할 일', bottomOf('doing'));
    await page.mouse.up();
    await page.waitForTimeout(300);
    order = await orderMatches('doing');
    if (order[order.length - 1] !== '보드에서 만든 할 일') throw new Error(`end: ${order.join(' | ')}`);
    return `${first[0].body}, then ${since(mark, 'PATCH', /\/items\//).length} PATCHes to reach the end`;
  });
  await step('board: keyboard - Shift+arrows move the focused card, focus follows it', async () => {
    const card = bcard('보드에서 만든 할 일');
    const id = await card.getAttribute('id');
    const focused = () => page.evaluate(() => document.activeElement?.id ?? '');
    await card.focus();
    let mark = requests.length;
    await page.keyboard.press('Shift+ArrowRight');
    await col('done').locator(`#${id}`).waitFor();
    await page.waitForTimeout(150);
    if (lastPatch(mark)?.work_state !== 'done') throw new Error(`sent ${JSON.stringify(lastPatch(mark))}`);
    if ((await focused()) !== id) throw new Error('focus did not follow the card');
    let order = await orderMatches('done');
    if (order[0] !== '보드에서 만든 할 일') throw new Error(`done: ${order.join(' | ')}`);
    await page.keyboard.press('Shift+ArrowDown');
    await page.waitForTimeout(200);
    order = await orderMatches('done');
    if (order[1] !== '보드에서 만든 할 일') throw new Error(`after down: ${order.join(' | ')}`);
    if ((await focused()) !== id) throw new Error('focus lost after reorder');
    // Into the collapsed column: it opens so the card stays reachable.
    await page.keyboard.press('Shift+ArrowRight');
    await col('cancelled').locator(`#${id}`).waitFor();
    if ((await focused()) !== id) throw new Error('focus lost in 취소');
    const live = await page.locator('p[aria-live="polite"].sr-only').innerText();
    if (!live.includes('취소로')) throw new Error(`announcement: ${live}`);
    // Plain arrows only walk.
    mark = requests.length;
    await page.keyboard.press('ArrowLeft');
    if ((await focused()) === id || !(await focused()).startsWith('bc-')) throw new Error('ArrowLeft did not move focus to a card');
    if (since(mark, 'PATCH', /\/items\//).length) throw new Error('walking sent a PATCH');
    return live;
  });
  await step('board: card menu by keyboard moves a card and takes one off the board (undo)', async () => {
    const card = bcard('보드에서 만든 할 일');
    await card.locator('.menu-btn').focus();
    await page.keyboard.press('Enter');
    const menu = page.getByRole('menu');
    await menu.waitFor();
    await shot('board-menu');
    if (await menu.getByRole('menuitem', { name: '보드에서 내리기' }).count()) throw new Error('a task can not leave the board');
    let mark = requests.length;
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter'); // second item: 진행 중으로
    await col('doing').locator('.bcard', { hasText: '보드에서 만든 할 일' }).waitFor();
    if (lastPatch(mark)?.work_state !== 'doing') throw new Error(JSON.stringify(lastPatch(mark)));
    // Escape closes the menu and gives the focus back to its button.
    await card.locator('.menu-btn').click();
    await menu.waitFor();
    await page.keyboard.press('Escape');
    await menu.waitFor({ state: 'detached' });
    if (!(await page.evaluate(() => document.activeElement?.classList.contains('menu-btn')))) throw new Error('focus not back on the menu button');
    // An entry can leave the board; the entry itself stays.
    mark = requests.length;
    await bcard('비밀값 가리기 패턴 정리').locator('.menu-btn').click();
    await menu.getByRole('menuitem', { name: '보드에서 내리기' }).click();
    await bcard('비밀값 가리기 패턴 정리').waitFor({ state: 'detached' });
    if (lastPatch(mark)?.work_state !== null) throw new Error(JSON.stringify(lastPatch(mark)));
    await page.locator('.toast', { hasText: '보드에서 내렸습니다' }).getByRole('button', { name: '되돌리기' }).click();
    await col('todo').locator('.bcard', { hasText: '비밀값 가리기 패턴 정리' }).waitFor();
  });
  await step('board: a refused move goes back and says so', async () => {
    const before = { todo: await colTitles('todo'), doing: await colTitles('doing') };
    expect500 = true;
    await page.route('**/api/v1/items/*', (route) =>
      route.request().method() === 'PATCH'
        ? route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ error: 'internal', message: '일부러 낸 오류' }) })
        : route.fallback(),
    );
    await dragCardTo('M3 자동 서술', above(before.doing[0]));
    await page.mouse.up();
    await page.locator('.toast.error', { hasText: '되돌렸습니다' }).waitFor();
    await page.unroute('**/api/v1/items/*');
    await page.waitForTimeout(300);
    expect500 = false;
    const after = { todo: await colTitles('todo'), doing: await colTitles('doing') };
    if (!same(before, after)) throw new Error(`not restored: ${JSON.stringify(after)}`);
    await orderMatches('todo');
    await orderMatches('doing');
    await shot('board-rollback');
    await page.locator('.toast.error').getByRole('button', { name: '알림 닫기' }).click();
  });
  await step('board: filters (project, kind, text) and the 30 days / all toggle', async () => {
    const all = await boardApi();
    await page.getByLabel('프로젝트').selectOption('dotfiles');
    await page.waitForResponse((r) => /\/api\/v1\/board\?.*project=dotfiles/.test(r.url()));
    await page.waitForTimeout(150);
    const dot = await page.locator('.bcard .title').allInnerTexts();
    if (!same(dot, ['README 정리'])) throw new Error(`project filter: ${dot.join(' | ')}`);
    await page.getByLabel('프로젝트').selectOption('');
    await page.getByRole('group', { name: '종류' }).getByRole('button', { name: '일지' }).click();
    await page.waitForResponse((r) => /\/api\/v1\/board\?.*kind=entry/.test(r.url()));
    await page.waitForTimeout(150);
    const kinds = await page.locator('.bcard .kind').allInnerTexts();
    if (kinds.length === 0 || kinds.some((k) => k !== '일지')) throw new Error(`kind filter: ${kinds.join(',')}`);
    await page.getByRole('group', { name: '종류' }).getByRole('button', { name: '전체' }).click();
    await page.waitForResponse((r) => /\/api\/v1\/board\?done_days=30$/.test(r.url()));
    const mark = requests.length;
    await page.getByLabel('카드 찾기').fill('검색');
    await page.waitForTimeout(150);
    const found = await page.locator('.bcard .title').allInnerTexts();
    if (found.length === 0 || found.some((t) => !t.includes('검색'))) {
      // a tag may match as well
      const cards = await page.locator('.bcard').allInnerTexts();
      if (cards.some((t) => !t.includes('검색'))) throw new Error(`text filter: ${found.join(' | ')}`);
    }
    if (since(mark, 'GET', /\/board/).length) throw new Error('the text filter asked the server');
    await page.getByLabel('카드 찾기').fill('없는낱말zzz');
    await page.getByText('조건에 맞는 카드가 없습니다').waitFor();
    await page.getByRole('button', { name: '필터 지우기' }).click();
    await col('todo').locator('.bcard').first().waitFor();
    // Older finished work is cut by default and comes back with 전체.
    if (await bcard('스키마와 마이그레이션').count()) throw new Error('a card finished 45 days ago is shown in the 30 day view');
    await col('done').getByRole('button', { name: /오래된 \d+개 더 보기/ }).waitFor();
    await page.getByRole('group', { name: '완료·취소' }).getByRole('button', { name: '전체' }).click();
    await bcard('스키마와 마이그레이션').waitFor();
    if ((await colTitles('done')).length !== all.counts.done) throw new Error('전체 does not show every finished card');
    await shot('board-all');
    await page.getByRole('group', { name: '완료·취소' }).getByRole('button', { name: /최근 30일/ }).click();
    await bcard('스키마와 마이그레이션').waitFor({ state: 'detached' });
    return `dotfiles 1, entries ${kinds.length}, done ${all.columns.done.length} -> ${all.counts.done}`;
  });
  await step('board: a card opens the item where it lives; a task opens its form and follows its 상태', async () => {
    await bcard('로그인 쿠키가 HTTP에서 유지되지 않는 버그').locator('.title').click();
    await page.waitForURL(/\/journal\/\d{4}-\d{2}-\d{2}\?item=/);
    await page.locator('article.card.highlighted.open').waitFor();
    await page.goBack();
    await col('doing').locator('.bcard').first().waitFor();
    await bcard('검색 설계').locator('.title').click();
    await page.waitForURL(/\/pages\/01/);
    await page.goBack();
    await bcard('백업 복구 연습').locator('.title').click();
    const panel = page.locator('aside.panel');
    await panel.getByLabel('상태').waitFor();
    if (await panel.getByRole('group', { name: '진행 상태' }).count()) throw new Error('a task shows two state controls');
    const mark = requests.length;
    await panel.getByLabel('상태').selectOption('doing');
    await col('doing').locator('.bcard', { hasText: '백업 복구 연습' }).waitFor();
    if (lastPatch(mark)?.status !== 'doing') throw new Error(JSON.stringify(lastPatch(mark)));
    await panel.getByRole('button', { name: '속성 닫기' }).click();
    const item = (await boardApi()).columns.doing.find((c) => c.title === '백업 복구 연습');
    if (item?.status !== 'doing' || item?.work_state !== 'doing') throw new Error('task status and work_state differ');
  });
  await step('board: empty board explains how things get onto it', async () => {
    const empty = { columns: { todo: [], doing: [], done: [], cancelled: [] }, counts: { todo: 0, doing: 0, done: 0, cancelled: 0 }, projects: [] };
    await page.route('**/api/v1/board*', (route) => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(empty) }));
    await page.reload();
    await page.getByText('아직 보드에 올린 것이 없습니다').waitFor();
    await page.getByRole('button', { name: '대기 열에 할 일 추가' }).waitFor();
    await shot('board-empty');
    await page.unroute('**/api/v1/board*');
  });
  await step('journal: 보드에 올리기 on a collapsed card, then change and clear the state on the open card', async () => {
    await page.goto(`${BASE}/journal`);
    const card = page.locator('article.card', { hasText: '주간 정리 메모' });
    await card.locator('.head').waitFor();
    if ((await card.locator('.head').getAttribute('aria-expanded')) === 'true') await card.locator('.head').click();
    if (await card.locator('.badges .wstate').count()) throw new Error('the card already has a state');
    let mark = requests.length;
    await card.hover();
    await card.getByRole('button', { name: '보드에 올리기' }).click();
    await card.locator('.badges .wstate.s-todo').waitFor();
    if (!same(lastPatch(mark), { work_state: 'todo' })) throw new Error(JSON.stringify(lastPatch(mark)));
    if (await card.getByRole('button', { name: '보드에 올리기' }).count()) throw new Error('the action stays after use');
    const tags = await page.request.get(`${BASE}/api/v1/tags`).then((r) => r.json());
    if (tags.tags.some((t) => ['todo', '대기'].includes(t.name))) throw new Error('the state was stored as a tag');
    // The seeded states show as small marks on the collapsed cards.
    await page.locator('article.card', { hasText: '세션 이벤트를 일지 칸으로 접는 로직 구현' }).locator('.badges .wstate.s-done').waitFor();
    await shot('journal-state');
    await openCard(card);
    mark = requests.length;
    await card.getByLabel('진행 상태').selectOption('doing');
    await card.locator('.badges .wstate.s-doing').waitFor();
    if (!same(lastPatch(mark), { work_state: 'doing' })) throw new Error(JSON.stringify(lastPatch(mark)));
    await shot('journal-state-open');
    mark = requests.length;
    await card.getByLabel('진행 상태').selectOption('');
    await card.locator('.badges .wstate').waitFor({ state: 'detached' });
    if (!same(lastPatch(mark), { work_state: null })) throw new Error(JSON.stringify(lastPatch(mark)));
    await card.locator('.detail').getByRole('button', { name: '보드에 올리기' }).waitFor();
  });
  await step('properties panel: 진행 상태 for an entry, separate from tags and from the session record', async () => {
    const card = page.locator('article.card', { hasText: '주간 정리 메모' });
    await card.getByRole('button', { name: '속성' }).click();
    const panel = page.locator('aside.panel');
    const group = panel.getByRole('group', { name: '진행 상태' });
    await group.waitFor();
    const mark = requests.length;
    await group.getByRole('button', { name: '완료' }).click();
    await card.locator('.badges .wstate.s-done').waitFor();
    if (!same(lastPatch(mark), { work_state: 'done' })) throw new Error(JSON.stringify(lastPatch(mark)));
    if ((await group.getByRole('button', { name: '완료' }).getAttribute('aria-pressed')) !== 'true') throw new Error('not pressed');
    await shot('journal-state-panel');
    const item = (await boardApi()).columns.done.find((c) => c.title === '주간 정리 메모');
    if (!item || item.status !== 'final' || item.tags.includes('완료')) throw new Error(`stored: ${JSON.stringify(item)}`);
    await panel.getByRole('button', { name: '속성 닫기' }).click();
  });
  await step('pages and search: set a state on a document; 보드에 올리기 on a search result', async () => {
    await page.goto(`${BASE}/pages`);
    await page.locator('.tree a', { hasText: '읽을거리' }).click();
    const sel = page.locator('.doc-head').getByLabel('진행 상태');
    await sel.waitFor();
    let mark = requests.length;
    await sel.selectOption('todo');
    await page.locator('.doc-head .ws-select.s-todo').waitFor();
    if (!same(lastPatch(mark), { work_state: 'todo' })) throw new Error(JSON.stringify(lastPatch(mark)));
    await shot('pages-state');
    await page.goto(`${BASE}/search?q=${encodeURIComponent('플러그인 포장')}`);
    const hit = page.locator('.hit', { hasText: '플러그인 포장과 enable 명령' });
    await hit.waitFor();
    mark = requests.length;
    await hit.hover();
    await shot('search-to-board');
    await hit.getByRole('button', { name: '보드에 올리기' }).click();
    await hit.locator('.wstate.s-todo').waitFor();
    if (!same(lastPatch(mark), { work_state: 'todo' })) throw new Error(JSON.stringify(lastPatch(mark)));
    const todo = await apiTitles('todo');
    for (const t of ['읽을거리', '플러그인 포장과 enable 명령']) if (!todo.includes(t)) throw new Error(`${t} is not on the board`);
  });
  await step('board: 1024px wide and dark theme', async () => {
    await page.goto(`${BASE}/board`);
    await col('todo').locator('.bcard').first().waitFor();
    // An earlier keyboard move opened 취소 (remembered); fold it again for the pictures.
    if (await page.getByRole('button', { name: '취소 열 접기' }).count()) await page.getByRole('button', { name: '취소 열 접기' }).click();
    await shot('board-final');
    const fits = async () => {
      const m = await page.evaluate(() => {
        const b = document.querySelector('.board');
        const cols = [...document.querySelectorAll('.col:not(.collapsed)')].map((c) => Math.round(c.getBoundingClientRect().width));
        return { page: document.documentElement.scrollWidth - window.innerWidth, board: b.scrollWidth - b.clientWidth, cols };
      });
      if (m.page > 0) throw new Error(`the page scrolls sideways by ${m.page}px`);
      if (m.cols.some((w) => w < 230)) throw new Error(`columns ${m.cols.join('/')}px`);
      return m;
    };
    await page.setViewportSize({ width: 1024, height: 768 });
    await page.waitForTimeout(150);
    const narrow = await fits();
    await shot('board-1024');
    // With 취소 open the four columns do not fit: the board scrolls, the page does not.
    await page.getByRole('button', { name: '취소 열 펼치기' }).click();
    const four = await fits();
    if (four.board <= 0) throw new Error('four columns at 1024px should scroll inside the board');
    await page.getByRole('button', { name: '취소 열 접기' }).click();
    await page.getByRole('button', { name: '테마: 어둡게' }).click();
    await shot('board-1024-dark');
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.waitForTimeout(150);
    await shot('board-dark');
    await page.goto(`${BASE}/journal`);
    await page.locator('article.card .badges .wstate').first().waitFor();
    await shot('journal-state-dark');
    await page.getByRole('button', { name: '테마: 시스템 설정 따름' }).click();
    return `1024px: columns ${narrow.cols.join('/')}px, board scroll ${narrow.board}px; four columns scroll ${four.board}px`;
  });

  // ---- projects ----
  const projectsApi = async () => (await page.request.get(`${BASE}/api/v1/projects`)).json();
  const projectApi = async (name) => (await page.request.get(`${BASE}/api/v1/projects/${encodeURIComponent(name)}`)).json();
  const noSidewaysScroll = async () => {
    const over = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    if (over > 0) throw new Error(`the page scrolls sideways by ${over}px`);
  };
  await step('projects: list by recent work with sessions, time, activity strip, board counts and capture marks', async () => {
    await page.getByRole('link', { name: '프로젝트', exact: true }).click();
    await page.waitForURL('**/projects');
    await page.locator('.prow').first().waitFor();
    const api = (await projectsApi()).projects;
    const names = await page.locator('.prow .name').allInnerTexts();
    if (names.length !== api.length) throw new Error(`${names.length} rows for ${api.length} projects`);
    const real = api.filter((x) => x.name !== '' && x.count > 0).map((x) => x.name);
    if (!same(names.slice(0, real.length), real)) throw new Error(`order: ${names.join(', ')}`);
    if (names[names.length - 1] !== 'old-experiments') throw new Error(`a project without items should be last: ${names.slice(-2).join(', ')}`);
    if (!(await page.locator('.prow', { hasText: 'old-experiments' }).getAttribute('class')).includes('idle')) throw new Error('not muted');
    const row = page.locator('.prow', { hasText: 'rss-reader' });
    const text = (await row.innerText()).replace(/\s+/g, ' ');
    for (const part of ['~/work/rss-reader', '3 세션', '활동', '기록 중', '목록 화면 키보드 이동', '진행 중 1']) {
      if (!text.includes(part)) throw new Error(`rss-reader row lacks "${part}": ${text}`);
    }
    if ((await row.locator('.wk.on').count()) === 0) throw new Error('no activity in the strip');
    if ((await page.locator('.wk').count()) !== api.length * 12) throw new Error('strip cells');
    await page.locator('.wk.on').first().waitFor();
    await shot('projects');
    await page.getByLabel('프로젝트 찾기').fill('infra');
    const found = await page.locator('.prow .name').allInnerTexts();
    if (!same([...found].sort(), ['backup-scripts', 'home-infra'])) throw new Error(`filter: ${found.join(', ')}`);
    await page.getByLabel('프로젝트 찾기').fill('');
    return `${api.length} projects, first ${names[0]}`;
  });
  await step('project page: sessions newest first, a multi-day session opens into its days', async () => {
    await page.locator('.prow .name', { hasText: 'ml-playground' }).click();
    await page.waitForURL('**/projects/ml-playground');
    await page.locator('.session').first().waitFor();
    const api = await projectApi('ml-playground');
    const titles = await page.locator('.session .stitle').allInnerTexts();
    if (!same(titles, api.sessions.map((x) => x.title))) throw new Error(`sessions: ${titles.join(' | ')}`);
    if ((await page.locator('.session.open').count()) !== 1 || !(await page.locator('.session').first().getAttribute('class')).includes('open')) {
      throw new Error('the latest session should start open, the others closed');
    }
    const long = page.locator('.session', { hasText: '학습률 스케줄 실험' });
    const head = (await long.locator('.shead').innerText()).replace(/\s+/g, ' ');
    if (!/\d+\/\d+–\d+\/\d+ · 8일 · 활동 \d+시간/.test(head)) throw new Error(`period: ${head}`);
    if (!head.includes('가져옴') || !head.includes('서술 없음') || !head.includes('lr-sweep')) throw new Error(`marks: ${head}`);
    if (!(await long.locator('.chips').innerText()).includes('파일')) throw new Error('no fact chips');
    await long.locator('.shead').focus();
    await page.keyboard.press('Enter');
    const days = long.locator('.days li');
    await days.first().waitFor();
    if ((await days.count()) !== 8) throw new Error(`${await days.count()} days`);
    // The repeated session title is not printed again on every day.
    if ((await days.first().locator('.dtitle').innerText()).trim() !== '1일차') throw new Error(await days.first().locator('.dtitle').innerText());
    const href = await days.first().locator('a.day').getAttribute('href');
    if (!/^\/journal\/\d{4}-\d{2}-\d{2}\?item=/.test(href)) throw new Error(`day link ${href}`);
    const facts = (await page.locator('header.facts').innerText()).replace(/\s+/g, ' ');
    if (!facts.includes('4 세션') || !facts.includes('15 일지 칸') || !facts.includes('~/work/ml-playground')) throw new Error(`header: ${facts}`);
    if ((await page.locator('.files li').count()) !== api.top_files.length) throw new Error('top files');
    await shot('project-detail');
    return `${titles.length} sessions, ${api.top_files.length} files`;
  });
  await step('project page: a day gets a state in place; the board link carries the project', async () => {
    const long = page.locator('.session', { hasText: '학습률 스케줄 실험' });
    const mark = requests.length;
    await long.locator('.days li').nth(7).getByLabel('진행 상태').selectOption('doing');
    await page.locator('.bcounts .bc', { hasText: '진행 중' }).locator('strong', { hasText: '1' }).waitFor();
    if (!same(lastPatch(mark), { work_state: 'doing' })) throw new Error(JSON.stringify(lastPatch(mark)));
    const api = await projectApi('ml-playground');
    if (api.project.work_states.doing !== 1 || api.project.work_states.todo !== 1) throw new Error(JSON.stringify(api.project.work_states));
    await page.getByRole('link', { name: '보드에서 보기' }).click();
    await page.waitForURL(/\/board\?project=ml-playground$/);
    await col('doing').locator('.bcard').first().waitFor();
    const chips = await page.locator('.bcard .chip.project').allInnerTexts();
    if (chips.length !== 2 || chips.some((c) => c !== 'ml-playground')) throw new Error(`board cards: ${chips.join(',')}`);
    if ((await page.getByLabel('프로젝트').inputValue()) !== 'ml-playground') throw new Error('the filter does not show the project');
    // ... and the card's project chip leads back.
    await page.locator('.bcard .chip.project').first().click();
    await page.waitForURL('**/projects/ml-playground');
    await page.locator('.session').first().waitFor();
  });
  await step('project page: the note is created by its first save (PUT), later edits are PATCHes with If-Match', async () => {
    let mark = requests.length;
    await page.getByText('이 프로젝트가 무엇이고 지금 어디까지 왔는지').waitFor();
    await page.locator('.note-read').click();
    const note = page.locator('.note .ws-prose');
    await note.waitFor();
    await page.keyboard.type('학습 실험 모음. **지금**: 혼합 정밀도 학습을 켜는 중');
    await page.locator('h1.view-title').click();
    await page.waitForTimeout(400);
    let writes = requests.slice(mark).filter((r) => r.method !== 'GET');
    if (writes.length !== 1 || writes[0].method !== 'PUT' || !/\/projects\/ml-playground\/note$/.test(writes[0].path)) {
      throw new Error(`first save: ${writes.map((r) => `${r.method} ${r.path}`)}`);
    }
    if (!JSON.parse(writes[0].body).body_md.includes('**지금**')) throw new Error(writes[0].body);
    await page.getByRole('link', { name: '문서로 열기' }).waitFor();
    mark = requests.length;
    await note.click();
    await page.keyboard.press('Control+End');
    await page.keyboard.type(' (메모 고침)');
    await page.locator('h1.view-title').click();
    await page.waitForTimeout(400);
    writes = requests.slice(mark).filter((r) => r.method !== 'GET');
    if (writes.length !== 1 || writes[0].method !== 'PATCH' || !writes[0].headers['if-match']) throw new Error(`second save: ${writes.map((r) => `${r.method} ${r.path}`)}`);
    const stored = (await projectApi('ml-playground')).note;
    if (!stored?.body_md.includes('(메모 고침)') || stored.kind !== 'page') throw new Error(JSON.stringify(stored));
    await shot('project-detail-note');
  });
  await step('project page: rename, and a merge that warns it cannot be undone', async () => {
    await page.getByRole('button', { name: '이름 바꾸기' }).click();
    const dialog = page.locator('dialog.rename');
    await dialog.getByLabel('새 이름').fill('ml-lab');
    if (await dialog.getByRole('alert').count()) throw new Error('a plain rename should not warn');
    let mark = requests.length;
    await dialog.getByRole('button', { name: '이름 바꾸기' }).click();
    await page.waitForURL('**/projects/ml-lab');
    await page.locator('.session').first().waitFor();
    const posts = since(mark, 'POST', /\/projects\/ml-playground\/rename$/);
    if (posts.length !== 1 || !same(JSON.parse(posts[0].body), { to: 'ml-lab' })) throw new Error(posts.map((r) => r.body).join(' '));
    if ((await page.locator('.session').count()) !== 4) throw new Error('sessions did not follow the rename');
    if (!(await page.locator('.note').innerText()).includes('학습 실험 모음')) throw new Error('the note did not follow the rename');
    // Merge keymap into dotfiles.
    await page.goto(`${BASE}/projects/keymap`);
    await page.locator('.session').first().waitFor();
    await page.getByRole('button', { name: '이름 바꾸기' }).click();
    await dialog.getByLabel('새 이름').fill('dotfiles');
    await dialog.getByRole('alert').filter({ hasText: '되돌릴 수 없습니다' }).waitFor();
    await shot('project-merge');
    mark = requests.length;
    await dialog.getByRole('button', { name: '‘dotfiles’ 에 합치기' }).click();
    await page.waitForURL('**/projects/dotfiles');
    await page.locator('.session .stitle', { hasText: '한영 전환 키와 레이어 정리' }).waitFor();
    if (since(mark, 'POST', /\/projects\/keymap\/rename$/).length !== 1) throw new Error('no rename request');
    const names = (await projectsApi()).projects.map((x) => x.name);
    if (names.includes('keymap') || names.includes('ml-playground') || !names.includes('ml-lab')) throw new Error(names.join(','));
  });
  await step('projects: the group without a project, a missing project, and project chips as links', async () => {
    await page.goto(`${BASE}/projects`);
    await page.locator('.prow .name', { hasText: '프로젝트 없음' }).click();
    await page.waitForURL('**/projects/~none');
    await page.locator('h1.view-title', { hasText: '프로젝트 없음' }).waitFor();
    await page.locator('.items li').first().waitFor();
    if (await page.getByRole('button', { name: '이름 바꾸기' }).count()) throw new Error('the no-project group can not be renamed');
    expect404 = true;
    await page.goto(`${BASE}/projects/${encodeURIComponent('없는 프로젝트')}`);
    await page.getByText('프로젝트를 찾을 수 없습니다').waitFor();
    expect404 = false;
    // journal card (collapsed header), search result, journal summary
    await page.goto(`${BASE}/journal`);
    const card = page.locator('article.card', { hasText: '세션 이벤트를 일지 칸으로 접는 로직 구현' });
    if ((await card.locator('.head').getAttribute('aria-expanded')) === 'true') await card.locator('.head').click();
    await card.locator('.head .chip.project').click();
    await page.waitForURL('**/projects/workspace');
    await page.locator('.session').first().waitFor();
    await page.goto(`${BASE}/search?q=${encodeURIComponent('tmux')}`);
    await page.locator('.row-link .chip.project', { hasText: 'dotfiles' }).first().click();
    await page.waitForURL('**/projects/dotfiles');
  });
  await step('projects: 1024px wide and dark theme', async () => {
    await page.goto(`${BASE}/projects`);
    await page.locator('.wk.on').first().waitFor();
    await page.setViewportSize({ width: 1024, height: 768 });
    await page.waitForTimeout(150);
    await noSidewaysScroll();
    await shot('projects-1024');
    await page.getByRole('button', { name: '테마: 어둡게' }).click();
    await shot('projects-1024-dark');
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.waitForTimeout(150);
    await shot('projects-dark');
    await page.goto(`${BASE}/projects/ml-lab`);
    await page.locator('.session').first().waitFor();
    await page.locator('.session', { hasText: '학습률 스케줄 실험' }).locator('.shead').click();
    await page.locator('.session', { hasText: '학습률 스케줄 실험' }).locator('.days li').first().waitFor();
    await shot('project-detail-dark');
    await page.setViewportSize({ width: 1024, height: 768 });
    await page.waitForTimeout(150);
    await noSidewaysScroll();
    const side = await page.evaluate(() => {
      const m = document.querySelector('.cols .main').getBoundingClientRect();
      const s = document.querySelector('.cols .side').getBoundingClientRect();
      return { below: s.top >= m.bottom - 1, main: Math.round(m.width) };
    });
    if (!side.below) throw new Error('the side sections should move below the sessions at 1024px');
    await shot('project-detail-1024-dark');
    await page.getByRole('button', { name: '테마: 시스템 설정 따름' }).click();
    await shot('project-detail-1024');
    await page.setViewportSize({ width: 1440, height: 900 });
    return `sessions column ${side.main}px at 1024`;
  });

  // ---- dark theme ----
  await step('dark theme: journal, timetable, gantt, pages', async () => {
    await page.getByRole('button', { name: '테마: 어둡게' }).click();
    await page.goto(`${BASE}/journal`);
    await page.locator('article.card .head').first().waitFor();
    await shot('journal-dark');
    await page.goto(`${BASE}/timetable`);
    await page.locator('.ec-event').first().waitFor();
    await shot('timetable-dark');
    await page.goto(`${BASE}/gantt`);
    await page.locator('.wx-bar').first().waitFor();
    await shot('gantt-dark');
    await page.goto(`${BASE}/pages`);
    await page.locator('.tree a', { hasText: 'workspace 로드맵' }).click();
    await page.locator('.doc-editor .ws-prose h1').waitFor();
    await shot('pages-dark');
    await page.getByRole('button', { name: '테마: 시스템 설정 따름' }).click();
  });

  await step('logout returns to login', async () => {
    await page.getByRole('button', { name: '로그아웃' }).click();
    await page.waitForURL('**/login');
  });

  await step('narrow window: rail collapses, journal still readable', async () => {
    await page.setViewportSize({ width: 760, height: 900 });
    await page.getByLabel('아이디').fill('owner');
    await page.getByLabel('비밀번호').fill('workspace-mock');
    await page.getByRole('button', { name: '로그인' }).click();
    await page.locator('article.card').first().waitFor();
    await shot('journal-narrow');
  });
} catch (e) {
  record('script', false, String(e?.stack ?? e));
} finally {
  await browser?.close();
  server.kill();
}

const failed = results.filter((r) => !r.ok);
console.log(`\n${results.length - failed.length}/${results.length} steps passed`);
if (problems.length) {
  console.log(`\nbrowser problems (${problems.length}):`);
  for (const p of [...new Set(problems)]) console.log(`  ${p}`);
} else {
  console.log('no console errors, page errors, failed or external requests');
}
if (failed.length && /EADDRINUSE|error/i.test(serverLog)) console.log(`\nserver log:\n${serverLog}`);
process.exit(failed.length || problems.length ? 1 : 0);
