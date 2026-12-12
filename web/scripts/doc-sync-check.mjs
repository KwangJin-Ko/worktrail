// Checks in a real browser that an open document follows what is changed elsewhere, and that
// neither side loses text without a notice. "Elsewhere" is the server's document tools (the MCP
// endpoint, as Claude Code calls them); the document is open in the documents view meanwhile.
// One line per check: "ok" or "FAIL" with what was seen.
//
//   WORKTRAIL_BASE=http://<host>:<port> WORKTRAIL_USER=<account> WORKTRAIL_PASSWORD=<password> \
//   WORKTRAIL_TOKEN=<API token> npm run check:sync
//
// The run WRITES TEST DOCUMENTS. It creates documents whose titles start with "doc-sync-check",
// edits them through the web UI and through the tools, and moves them to the trash at the end.
// It is meant for a scratch server (`worktrail serve` on a throwaway data directory), not for the
// one that holds real work. There are no defaults, so it cannot reach a server by accident.
//
// Environment:
//   WORKTRAIL_BASE        server address (required)
//   WORKTRAIL_USER        account name (required)
//   WORKTRAIL_PASSWORD    its password (required)
//   WORKTRAIL_TOKEN       an API token of that account, made with `worktrail token new` (required:
//                         the tools take a token, never the browser's cookie)
//   WORKTRAIL_SYNC_ONLY   comma-separated check names to run (default: all):
//                         takeover,conflict-small,conflict-large,caret,undo,composing,stay,title-space,
//                         history,panel,panel-follow,panel-typed,list-fail,stamp,leave-failed,kept-copy,
//                         leave-saved,leave-return
//   WORKTRAIL_SYNC_WEB    folder of a built web UI (web/dist) to load in place of the one the server
//                         serves: checks a build before it is installed
//   WORKTRAIL_SYNC_DEBUG  set to print the write requests of a failed check
// On a machine without Chromium's system libraries or without fonts, point LD_LIBRARY_PATH at
// unpacked libraries and FONTCONFIG_FILE at a fonts.conf that lists a folder with a Korean font.
import { existsSync, readFileSync } from 'node:fs';
import { extname, join, resolve } from 'node:path';
import { chromium } from 'playwright';

const BASE = (process.env.WORKTRAIL_BASE ?? '').replace(/\/+$/, '');
const USER = process.env.WORKTRAIL_USER ?? '';
const PASSWORD = process.env.WORKTRAIL_PASSWORD ?? '';
const TOKEN = process.env.WORKTRAIL_TOKEN ?? '';
const ONLY = (process.env.WORKTRAIL_SYNC_ONLY ?? '').split(',').map((s) => s.trim()).filter(Boolean);
const WEB = process.env.WORKTRAIL_SYNC_WEB ? resolve(process.env.WORKTRAIL_SYNC_WEB) : null;
const DEBUG = !!process.env.WORKTRAIL_SYNC_DEBUG;

const missing = Object.entries({ WORKTRAIL_BASE: BASE, WORKTRAIL_USER: USER, WORKTRAIL_PASSWORD: PASSWORD, WORKTRAIL_TOKEN: TOKEN })
  .filter(([, value]) => !value)
  .map(([name]) => name);
if (missing.length) {
  console.error(`${missing.join(', ')} required. This run writes test documents: point it at a scratch server.`);
  process.exit(2);
}
if (WEB && !existsSync(join(WEB, 'index.html'))) {
  console.error(`WORKTRAIL_SYNC_WEB: no index.html in ${WEB} (run \`npm run build\` first).`);
  process.exit(2);
}

// The view's own timing (views/Pages.svelte): it looks at the server every 5 s and saves 0.9 s
// after the last change.
const SYNC_MS = 5000;
const SAVE_MS = 900;
/** How long the slow-line checks hold every save back, so that a second action lands while it is on its way. */
const HOLD_MS = 1500;
const PREFIX = 'doc-sync-check';
const RUN = Date.now().toString(36);

const results = [];
const record = (name, ok, detail = '') => {
  results.push({ name, ok, detail });
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${name}${detail ? ` - ${detail}` : ''}`);
};
const assert = (cond, message) => {
  if (!cond) throw new Error(message);
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const show = (value) => JSON.stringify(value);

// ---- the server, as a program reaches it (bearer token) ----
const AUTH = { Authorization: `Bearer ${TOKEN}` };
async function rest(method, path, body) {
  const res = await fetch(`${BASE}/api/v1${path}`, {
    method,
    headers: body === undefined ? AUTH : { ...AUTH, 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!res.ok) throw new Error(`${method} ${path} -> ${res.status}`);
  return res.status === 204 ? null : res.json();
}
const getItem = async (id) => (await rest('GET', `/items/${id}`)).item;
const made = [];
/** A test document of this run. */
async function createDoc(name, body_md) {
  const doc = await rest('POST', '/items', { kind: 'page', title: `${PREFIX} ${RUN} ${name}`, body_md });
  made.push(doc.id);
  return doc;
}
/** One call of a tool of the MCP endpoint, as Claude Code makes it. */
async function tool(name, args) {
  const res = await fetch(`${BASE}/mcp`, {
    method: 'POST',
    headers: { ...AUTH, 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name, arguments: args } }),
  });
  if (!res.ok) throw new Error(`tool ${name} -> ${res.status}`);
  const answer = await res.json();
  const text = answer.result?.content?.[0]?.text ?? answer.error?.message ?? '';
  if (answer.error || answer.result?.isError) throw new Error(`tool ${name} refused: ${text.split('\n')[0]}`);
  return text;
}

// ---- bodies ----
const THREE = '문단 가.\n\n문단 나.\n\n문단 다.\n';
const LAST = '끝 문단: 원래 문장.';
/** Sections with a list, a table and a code block, and one last paragraph for the tool to change. */
function sections(count) {
  const lines = [];
  for (let i = 1; i <= count; i++) {
    lines.push(`## 구역 ${i}`, '', `- 점검 항목 **중요** 와 \`value_${i}\``, `- 참고 [자료](https://example.com/doc/${i})`, '');
    lines.push('| 항목 | 수치 |', '| --- | --- |', `| k${i} | ${i * 3} |`, '', '```sh', `echo step ${i}`, '```', '');
  }
  lines.push(LAST, '');
  return lines.join('\n');
}

let browser;
let context;
const pageErrors = [];
/** The pages the running check opened, with their request logs. */
let opened = [];
/** A page on a document of this run, with its API requests recorded. */
async function openDoc(id, { dialogs = null, holdSaves = false } = {}) {
  const page = await context.newPage();
  const log = [];
  opened.push({ page, log });
  page.on('request', (req) => {
    const url = new URL(req.url());
    if (!url.pathname.startsWith('/api/v1/')) return;
    const entry = { method: req.method(), path: url.pathname.slice('/api/v1'.length) + url.search, ifMatch: req.headers()['if-match'] ?? null, body: req.postData(), status: null };
    log.push(entry);
    req.response().then((res) => (entry.status = res ? res.status() : null), () => {});
  });
  page.on('pageerror', (err) => pageErrors.push(err.message));
  // Any question the browser asks is answered "no": for the leave question that means "stay".
  page.on('dialog', (d) => {
    dialogs?.push(d.type());
    d.dismiss().catch(() => {});
  });
  if (holdSaves) {
    await page.route('**/api/v1/items/*', async (route) => {
      if (route.request().method() === 'PATCH') await sleep(HOLD_MS);
      await route.fallback();
    });
  }
  await page.goto(`${BASE}/pages/${id}`);
  await page.locator('.doc-editor .ws-prose').waitFor({ timeout: 20000 });
  await page.waitForTimeout(400);
  return { page, log };
}
// The two notices under the title: "changed elsewhere first" and "a kept draft of this document".
// (The save indicator carries the class "conflict" too, hence the element name.)
const NOTICE = { conflict: '.doc-head div.conflict:not(.recovered)', kept: '.doc-head div.conflict.recovered' };
/** What the documents view shows right now. */
const ui = (page) =>
  page.evaluate((notice) => {
    const q = (s) => document.querySelector(s);
    const prose = q('.doc-editor .ws-prose');
    const sel = window.getSelection();
    let caret = null;
    if (prose && sel && sel.rangeCount && prose.contains(sel.anchorNode)) {
      const range = document.createRange();
      range.selectNodeContents(prose);
      range.setEnd(sel.anchorNode, sel.anchorOffset);
      caret = range.toString().length;
    }
    return {
      title: q('.doc-head input.title')?.value ?? null,
      indicator: q('.doc-meta .save')?.textContent.trim() ?? null,
      conflict: !!q(notice.conflict),
      kept: !!q(notice.kept),
      text: prose ? prose.innerText : null,
      caret,
      inEditor: !!prose && document.activeElement === prose,
    };
  }, NOTICE);
/** Wait for something in the view; when it does not come, say what was missing and what the view shows instead. */
async function soon(page, missing, waiting) {
  try {
    await waiting;
  } catch {
    const s = await ui(page).catch(() => null);
    throw new Error(`${missing} (save indicator ${show(s?.indicator ?? null)}, conflict notice ${s ? (s.conflict ? 'shown' : 'not shown') : 'unknown'})`);
  }
}
const saved = (page) =>
  soon(page, 'the text was not saved', page.waitForFunction(() => document.querySelector('.doc-meta .save')?.classList.contains('saved'), null, { timeout: 10000 }));
/**
 * What was just typed into the text, and its save. The editor may hold its report of a key back
 * for a moment (see conflict-large), and until then the indicator still says "saved".
 */
async function typedAndSaved(page) {
  await page.waitForFunction(() => !document.querySelector('.doc-meta .save')?.classList.contains('saved'), null, { timeout: 2000, polling: 20 }).catch(() => {});
  await saved(page);
}
/** Ask the server until it has what is expected; the failure names what it had instead. */
async function serverHas(read, ok, what, ms = 5000) {
  const until = Date.now() + ms;
  for (;;) {
    const value = await read();
    if (ok(value)) return value;
    assert(Date.now() < until, `${what}: the server has ${show(value)}`);
    await sleep(150);
  }
}
const conflictShown = (page, ms = 10000) => soon(page, 'no conflict notice came', page.locator(NOTICE.conflict).waitFor({ timeout: ms }));
const keptOffered = (page) => soon(page, 'the kept text was not offered when the document was opened again', page.locator(NOTICE.kept).waitFor({ timeout: 8000 }));
/** The text of the document shows `text` (what was changed elsewhere has been taken over). */
const textShown = (page, text, ms = 2 * SYNC_MS + 2000) =>
  soon(page, `the document does not show ${show(text)}`, page.waitForFunction((t) => document.querySelector('.doc-editor .ws-prose')?.innerText.includes(t), text, { timeout: ms }));
/** Put the caret at the end of an element of the text and type there. */
async function typeAtEnd(page, locator, text, delay = 0) {
  await locator.click();
  await page.keyboard.press('End');
  await page.keyboard.type(text, { delay });
}
const writes = (log, from = 0) => log.slice(from).filter((e) => e.method !== 'GET');
const refused = (log, from = 0) => writes(log, from).filter((e) => e.status === 409);
/** The view loads its list again when the window gets the focus; resolves once that request was answered. */
async function reloadList(page, log) {
  const mark = log.length;
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  const until = Date.now() + 5000;
  while (!log.slice(mark).some((e) => e.method === 'GET' && e.path.startsWith('/items?') && e.status !== null)) {
    assert(Date.now() < until, 'the list was not loaded again on window focus');
    await sleep(50);
  }
  // the panel and the dialog react to the new list after it
  await page.waitForTimeout(500);
}
const keptCopy = (page, id) => page.evaluate((key) => localStorage.getItem(key), `worktrail.pages.draft.${id}`);
const treeLink = (page, id) => page.locator(`.tree a[href="/pages/${id}"]`);

// ---- the checks ----
const checks = [];
const check = (name, what, fn) => checks.push({ name, what, fn });

check('takeover', 'an edit made through doc_edit appears in the open document, and typing goes on from it', async () => {
  const doc = await createDoc('takeover', THREE);
  const { page, log } = await openDoc(doc.id);
  await tool('doc_edit', { doc: doc.id, old_string: '문단 나.', new_string: '문단 나: 도구가 고친 문장.' });
  await textShown(page, '도구가 고친 문장');
  assert(!(await ui(page)).conflict, 'a conflict notice is shown although nothing was unsaved');
  assert(writes(log).length === 0, `the browser wrote while taking the edit over: ${show(writes(log).map((e) => e.body))}`);
  await typeAtEnd(page, page.locator('.doc-editor .ws-prose p').first(), ' (브라우저)');
  await typedAndSaved(page);
  const { body_md } = await getItem(doc.id);
  assert(body_md.includes('도구가 고친 문장') && body_md.includes('(브라우저)'), `stored body: ${show(body_md)}`);
  assert(refused(log).length === 0 && !(await ui(page)).conflict, 'the save after the takeover met a conflict');
  return 'shown within the sync interval, the next edit saved on top of it';
});

/** The owner types across at least one sync of the view while the tool's edit is already on the server. */
async function typingMeetsEdit(name, body) {
  const doc = await createDoc(name, body);
  const { page, log } = await openDoc(doc.id);
  const item = page.locator('.doc-editor .ws-prose li').first();
  // One saved edit first. It also shows how late the editor reports a key: it holds its report
  // back in a document that takes long to write out, which is when a sync could miss the typing.
  const t0 = Date.now();
  await typeAtEnd(page, item, '.');
  await page.waitForFunction(() => /dirty|saving/.test(document.querySelector('.doc-meta .save')?.className ?? ''), null, { timeout: 5000, polling: 5 });
  const lag = Date.now() - t0;
  await saved(page);
  // No pause long enough for the editor to report or for the autosave to run, and longer than
  // one sync interval in all. The tool's edit lands after the first keys: from then on the
  // document is behind, and the view must not take the edit over the typing.
  const typed = ' typed by the owner while the edit of the tool arrives: all of it has to stay here';
  const mark = log.length;
  const began = Date.now();
  let edit = null;
  for (const [i, ch] of [...typed].entries()) {
    await page.keyboard.type(ch);
    // (not awaited here: the typing goes on while the tool is called; a refusal is looked at below)
    if (i === 2) edit = tool('doc_edit', { doc: doc.id, old_string: LAST, new_string: '끝 문단: 도구가 바꾼 문장.' }).then(() => null, (e) => e);
    await sleep(70);
  }
  const refusal = await edit;
  if (refusal) throw refusal;
  assert(Date.now() - began > SYNC_MS, 'the typing did not last longer than a sync interval');
  await conflictShown(page);
  const onScreen = await item.innerText();
  const stored = (await getItem(doc.id)).body_md;
  assert(onScreen.includes(typed), `typed text is not on screen: ${show(onScreen)}`);
  assert(stored.includes('도구가 바꾼 문장'), 'the edit of the tool was written over');
  assert(!stored.includes('typed by the owner'), 'the typed text was stored over the edit of the tool');
  assert(refused(log, mark).length >= 1, 'no save was refused');
  // "Load the changed text" drops the typing on purpose and ends the conflict.
  await page.locator(`${NOTICE.conflict} button`).first().click();
  await textShown(page, '도구가 바꾼 문장', 5000);
  assert(!(await ui(page)).conflict, 'the conflict notice stays after taking the changed text');
  return `${body.length} characters, a key is reported after ${lag} ms, ${typed.length} typed characters kept on screen, conflict notice shown`;
}
check('conflict-small', 'typing while a tool edit arrives ends in the conflict notice, the typed text on screen (short document)', () =>
  typingMeetsEdit('conflict-small', sections(2)));
check('conflict-large', 'the same in a document of about 15,000 characters with tables and code blocks', () =>
  typingMeetsEdit('conflict-large', sections(106)));

check('caret', 'focus and caret stay in the text after a takeover, and the next keys are saved', async () => {
  const doc = await createDoc('caret', ['# 머리', '', '하나 문단', '', '둘 문단', '', '셋 문단', '', '넷 문단', ''].join('\n'));
  const { page, log } = await openDoc(doc.id);
  await page.locator('.doc-editor .ws-prose p', { hasText: '셋 문단' }).click();
  await page.keyboard.press('End');
  const before = await ui(page);
  assert(before.inEditor && before.caret !== null, 'the caret is not in the text');
  const added = ' (도구가 고침)';
  await tool('doc_edit', { doc: doc.id, old_string: '하나 문단', new_string: `하나 문단${added}` });
  await textShown(page, '도구가 고침');
  await page.waitForTimeout(300);
  const after = await ui(page);
  assert(after.inEditor, 'the editor lost the focus');
  assert(after.caret === before.caret + added.length, `the caret was behind ${before.caret} characters and is behind ${after.caret} (the tool added ${added.length} in front of it)`);
  await page.keyboard.type('ZZZ');
  await typedAndSaved(page);
  const { body_md } = await getItem(doc.id);
  assert(body_md.includes('셋 문단ZZZ'), `the next keys are not where the caret was: ${show(body_md)}`);
  assert(refused(log).length === 0 && !(await ui(page)).conflict, 'the save after the takeover met a conflict');
  return `caret ${before.caret} -> ${after.caret}, typed text saved at its place`;
});

check('undo', 'undo right after a takeover does not bring the replaced version back', async () => {
  const doc = await createDoc('undo', THREE);
  const { page, log } = await openDoc(doc.id);
  await typeAtEnd(page, page.locator('.doc-editor .ws-prose p').nth(2), ' 내가 씀');
  await typedAndSaved(page);
  await tool('doc_edit', { doc: doc.id, old_string: '문단 가.', new_string: '문단 가: 도구가 고친 문장.' });
  await textShown(page, '도구가 고친 문장');
  assert((await ui(page)).inEditor, 'the editor lost the focus');
  const mark = log.length;
  await page.keyboard.press('Control+z');
  await page.keyboard.press('Control+z');
  await page.waitForTimeout(SAVE_MS + 600);
  const s = await ui(page);
  assert(s.text.includes('도구가 고친 문장') && s.text.includes('내가 씀'), `after undo the document shows ${show(s.text)}`);
  assert(writes(log, mark).length === 0, `undo saved something: ${show(writes(log, mark).map((e) => e.body))}`);
  return 'the text stayed as it was taken over, nothing was saved';
});

check('composing', 'a word still being composed is not replaced by an edit made elsewhere, and is not doubled when it is finished', async () => {
  const doc = await createDoc('composing', '첫 문단입니다.\n\n둘째 문단입니다.\n');
  const { page } = await openDoc(doc.id);
  // Hangul as an input method composes it: the syllable is in the text while the method still holds it.
  const ime = await page.context().newCDPSession(page);
  await typeAtEnd(page, page.locator('.doc-editor .ws-prose p').nth(1), '');
  for (const text of ['ㅎ', '하', '한']) {
    await ime.send('Input.imeSetComposition', { text, selectionStart: text.length, selectionEnd: text.length });
    await sleep(120);
  }
  // It is saved like any other text, so nothing is unsaved while the edit of the tool arrives.
  await serverHas(async () => (await getItem(doc.id)).body_md, (body) => body.includes('둘째 문단입니다.한'), 'the syllable being composed was not saved');
  await tool('doc_edit', { doc: doc.id, old_string: '첫 문단입니다.', new_string: '첫 문단을 도구가 고침.' });
  await page.waitForTimeout(SYNC_MS + 1500);
  assert(!(await ui(page)).text.includes('도구가 고침'), 'the edit was taken over while a word was being composed');
  await ime.send('Input.insertText', { text: '한글' });
  await conflictShown(page);
  const s = await ui(page);
  assert(s.text.includes('둘째 문단입니다.한글') && !s.text.includes('한한'), `after the word was finished the text reads ${show(s.text)}`);
  assert((await getItem(doc.id)).body_md.includes('도구가 고침'), 'the edit of the tool was written over');
  return 'not taken over while composing, the finished word is there once, conflict notice shown';
});

check('stay', 'answering "stay" to the leave question does not make the next save a conflict', async () => {
  const doc = await createDoc('stay', '문단 가.\n\n문단 나.\n');
  const dialogs = [];
  const { page, log } = await openDoc(doc.id, { dialogs });
  const second = page.locator('.doc-editor .ws-prose p').nth(1);
  await typeAtEnd(page, second, ' one');
  // Inside the 0.9 s before the autosave: the browser asks, and the answer is "stay".
  await page.evaluate(() => setTimeout(() => location.reload(), 0));
  await page.waitForTimeout(SAVE_MS + 900);
  assert(dialogs.includes('beforeunload'), 'the browser did not ask before leaving with unsaved text');
  await saved(page);
  assert((await getItem(doc.id)).body_md.includes('문단 나. one'), 'the text typed before the question is not on the server');
  await typeAtEnd(page, second, ' two');
  await typedAndSaved(page);
  const s = await ui(page);
  assert(!s.conflict && refused(log).length === 0, `a save was refused after "stay" (indicator ${show(s.indicator)})`);
  assert((await getItem(doc.id)).body_md.includes('문단 나. one two'), 'the text typed after "stay" is not on the server');
  assert((await keptCopy(page, doc.id)) === null, 'the copy kept for the case of leaving is still there');
  return 'both edits saved, no conflict, no kept copy left';
});

check('title-space', 'a title typed with a space at its end is saved, kept in its box and continued without a conflict', async () => {
  const doc = await createDoc('title-space', '본문 한 줄.\n');
  const { page, log } = await openDoc(doc.id);
  const box = page.locator('.doc-head input.title');
  const spaced = `${doc.title} 계획 `;
  await box.click();
  await page.keyboard.press('End');
  await page.keyboard.type(' 계획 ');
  await saved(page);
  assert((await getItem(doc.id)).title === spaced.trim(), 'the server did not store the trimmed title');
  // Another field moves the version here, then a tool edit of the body is taken over: the title
  // is the same one all along, and its box keeps the space for the word that is still to come.
  await page.locator('.doc-meta .tags input').click();
  await page.keyboard.type('검토');
  await page.keyboard.press('Enter');
  await page.waitForTimeout(600);
  assert((await box.inputValue()) === spaced, `the title box lost the typed space after a tag was set: ${show(await box.inputValue())}`);
  await tool('doc_edit', { doc: doc.id, old_string: '본문 한 줄.', new_string: '본문 한 줄을 도구가 고침.' });
  await textShown(page, '도구가 고침');
  assert((await box.inputValue()) === spaced, `the title box lost the typed space in the takeover: ${show(await box.inputValue())}`);
  await box.click();
  await page.keyboard.press('End');
  await page.keyboard.type('초안');
  await saved(page);
  const item = await getItem(doc.id);
  const s = await ui(page);
  assert(!s.conflict && refused(log).length === 0, 'continuing the title was refused as a conflict');
  assert(item.title === `${spaced}초안` && item.tags.includes('검토'), `stored title ${show(item.title)}, tags ${show(item.tags)}`);
  assert(item.body_md.includes('도구가 고침'), 'the edit of the tool is gone');
  return 'saved trimmed, the space stayed in the box, the next word saved without a conflict';
});

check('history', 'the chosen row of the history dialog stays chosen when the list is loaded again', async () => {
  const doc = await createDoc('history', 'v0 body\n');
  for (let i = 1; i <= 4; i++) await rest('PATCH', `/items/${doc.id}`, { body_md: `v${i} body\n` });
  const { page, log } = await openDoc(doc.id);
  await page.locator('.doc-meta button', { hasText: '이력' }).click();
  const rows = page.locator('dialog[open] .list button');
  await rows.nth(3).waitFor();
  await rows.nth(3).click();
  const chosen = () =>
    page.evaluate(() => ({
      row: [...document.querySelectorAll('dialog[open] .list button')].findIndex((b) => b.classList.contains('active')),
      snapshot: document.querySelector('dialog[open] .snap')?.innerText.trim() ?? null,
    }));
  const before = await chosen();
  assert(before.row === 3 && before.snapshot === 'v0 body', `the fourth row shows ${show(before)}`);
  await reloadList(page, log);
  const after = await chosen();
  assert(after.row === 3 && after.snapshot === 'v0 body', `after the list was loaded again the dialog shows ${show(after)}`);
  await page.locator('dialog[open] button', { hasText: '이 상태로 복원' }).click();
  await page.locator('dialog[open]').waitFor({ state: 'detached', timeout: 5000 });
  const { body_md } = await getItem(doc.id);
  assert(body_md === 'v0 body\n', `restore stored ${show(body_md)}, not the chosen version`);
  return 'row and snapshot unchanged, restore stored the chosen version';
});

check('panel', 'text being typed into a field of the docked panel survives a reload of the list', async () => {
  const doc = await createDoc('panel', '문단 가.\n');
  const { page, log } = await openDoc(doc.id);
  const project = page.locator('aside.panel.docked input[list="ws-projects"]');
  await project.click();
  await page.keyboard.type('half typed');
  await reloadList(page, log);
  const state = await page.evaluate(() => {
    const el = document.querySelector('aside.panel.docked input[list="ws-projects"]');
    return { value: el?.value ?? null, focused: !!el && document.activeElement === el };
  });
  assert(state.value === 'half typed' && state.focused, `after the list was loaded again the field is ${show(state)}`);
  await page.keyboard.type(' project');
  await page.keyboard.press('Enter');
  await serverHas(async () => (await getItem(doc.id)).project, (project) => project === 'half typed project', 'the project typed in the panel was not saved');
  assert(refused(log).length === 0, 'the save of the panel was refused');
  return 'the field kept its text and the focus, and saved on Enter';
});

check('panel-follow', 'a panel field that only has the focus follows a rename made elsewhere and does not put the old title back', async () => {
  const doc = await createDoc('panel-follow', '문단 가.\n');
  const { page, log } = await openDoc(doc.id);
  const field = page.locator('aside.panel.docked label.field input.input').first();
  await field.click();
  const renamed = `${doc.title} 새 이름`;
  await tool('doc_write', { doc: doc.id, title: renamed, base_version: (await getItem(doc.id)).updated_at });
  await soon(
    page,
    'the title field of the panel did not take the new title',
    page.waitForFunction((title) => document.querySelector('aside.panel.docked label.field input.input')?.value === title, renamed, { timeout: 2 * SYNC_MS + 3000 }),
  );
  // Leaving the field saves what is in it when that differs from the item.
  await page.locator('.doc-editor .ws-prose p').first().click();
  await page.waitForTimeout(SAVE_MS + 600);
  const { title } = await getItem(doc.id);
  assert(title === renamed, `the title on the server is ${show(title)}`);
  assert(writes(log).length === 0, `the browser wrote: ${show(writes(log).map((e) => e.body))}`);
  assert((await page.locator('.doc-head input.title').inputValue()) === renamed, 'the title box of the document did not follow');
  return 'the field showed the new title, and leaving it sent nothing';
});

check('panel-typed', 'a title being typed into the panel while the document is renamed elsewhere does not write over that rename', async () => {
  const doc = await createDoc('panel-typed', '문단 가.\n');
  const { page, log } = await openDoc(doc.id);
  const field = page.locator('aside.panel.docked label.field input.input').first();
  await field.click();
  await page.keyboard.press('End');
  await page.keyboard.type(' 내 제목');
  const renamed = `${doc.title} 도구가 바꿈`;
  await tool('doc_write', { doc: doc.id, title: renamed, base_version: (await getItem(doc.id)).updated_at });
  // The view takes the rename over (and the panel looks at the server again); the field keeps what is typed.
  await soon(page, 'the title box of the document did not take the rename over', page.waitForFunction((title) => document.querySelector('.doc-head input.title')?.value === title, renamed, { timeout: 2 * SYNC_MS + 2000 }));
  await page.waitForTimeout(800);
  assert((await field.inputValue()) === `${doc.title} 내 제목`, `the panel field lost what was typed: ${show(await field.inputValue())}`);
  await page.keyboard.press('Enter');
  await page.waitForTimeout(SAVE_MS);
  const { title } = await getItem(doc.id);
  assert(title === renamed, `the rename was written over: the title on the server is ${show(title)}`);
  await soon(page, 'the panel did not say that the title was changed elsewhere', page.locator('aside.panel.docked .alert').waitFor({ timeout: 5000 }));
  assert(refused(log).length >= 1, 'the save of the panel was not refused');
  return 'the save of the panel was refused, the panel said so, the rename stayed';
});

check('list-fail', 'a reload of the list that fails keeps the list that is there', async () => {
  const doc = await createDoc('list-fail', '본문.\n');
  const { page, log } = await openDoc(doc.id);
  let failNext = true;
  await page.route('**/api/v1/items?*', (route) => {
    if (!failNext) return route.fallback();
    failNext = false;
    return route.abort('connectionfailed');
  });
  const tree = () => page.evaluate(() => ({ rows: document.querySelectorAll('.tree .nodes li').length, error: !!document.querySelector('.tree .state') }));
  const before = await tree();
  const mark = log.length;
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await page.waitForTimeout(1200);
  assert(log.slice(mark).some((e) => e.path.startsWith('/items?')), 'the list was not loaded again on window focus');
  const after = await tree();
  assert(before.rows > 0 && after.rows === before.rows && !after.error, `the tree had ${before.rows} rows and shows ${show(after)}`);
  return `${after.rows} rows stayed`;
});

check('stamp', 'a title save repeated over a tool edit does not let the body typed meanwhile write over that edit (slow line)', async () => {
  const doc = await createDoc('stamp', THREE);
  const { page, log } = await openDoc(doc.id, { holdSaves: true });
  const box = page.locator('.doc-head input.title');
  await box.click();
  await page.keyboard.press('End');
  await page.keyboard.type(' v2');
  // (after the first key, so that the view cannot take the edit over before the title is typed)
  await tool('doc_edit', { doc: doc.id, old_string: '문단 나.', new_string: '문단 나: 도구가 다시 씀.' });
  // The title save is refused once and repeated on top of the tool's version; while it is on its
  // way the owner types into the body as it was before that edit.
  await page.waitForTimeout(SAVE_MS + 300);
  await typeAtEnd(page, page.locator('.doc-editor .ws-prose p').nth(2), ' MINE');
  await conflictShown(page, 3 * HOLD_MS + SAVE_MS + 6000);
  const item = await getItem(doc.id);
  assert(item.title === `${doc.title} v2`, `stored title ${show(item.title)}`);
  assert(item.body_md.includes('도구가 다시 씀') && !item.body_md.includes('MINE'), `the edit of the tool was written over: ${show(item.body_md)}`);
  assert((await ui(page)).text.includes('MINE'), 'the typed text is not on screen');
  return `title saved, body save refused (${refused(log).length} refusals), conflict notice shown`;
});

check('leave-failed', 'leaving while a save that fails is on its way does not save on top of the version the list knows (slow line)', async () => {
  const doc = await createDoc('leave-failed', THREE);
  const other = await createDoc('leave-failed other', '다른 문서.\n');
  const { page, log } = await openDoc(doc.id, { holdSaves: true });
  await treeLink(page, other.id).waitFor();
  await typeAtEnd(page, page.locator('.doc-editor .ws-prose p').nth(2), ' MINE');
  await tool('doc_edit', { doc: doc.id, old_string: '문단 나.', new_string: '문단 나: 도구가 다시 씀.' });
  // The list learns the tool's version; the open document cannot take it (it has unsaved text).
  await reloadList(page, log);
  // The autosave, sent on the version from before the edit, is on its way now and will be refused.
  await page.waitForTimeout(SAVE_MS);
  await treeLink(page, other.id).click();
  await page.waitForTimeout(2 * HOLD_MS + 2000);
  const { body_md } = await getItem(doc.id);
  assert(body_md.includes('도구가 다시 씀') && !body_md.includes('MINE'), `the edit of the tool was written over: ${show(body_md)}`);
  assert(writes(log).every((e) => e.status === 409), `a save went through: ${show(writes(log).map((e) => [e.status, e.ifMatch]))}`);
  assert((await keptCopy(page, doc.id))?.includes('MINE'), 'the text that could not be saved was not kept');
  await treeLink(page, doc.id).click();
  await keptOffered(page);
  return 'both saves refused, the text kept and offered when the document is opened again';
});

check('kept-copy', 'a save that lands after the document was left does not remove the copy of newer text (slow line)', async () => {
  const doc = await createDoc('kept-copy', '문단 가.\n');
  const other = await createDoc('kept-copy other', '다른 문서.\n');
  const { page } = await openDoc(doc.id);
  await treeLink(page, other.id).waitFor();
  // Every save is held back, and the second one (the save on leaving) is cut off.
  let saves = 0;
  await page.route('**/api/v1/items/*', async (route) => {
    if (route.request().method() !== 'PATCH') return route.fallback();
    const nth = ++saves;
    await sleep(HOLD_MS);
    return nth === 2 ? route.abort('connectionfailed') : route.fallback();
  });
  const first = page.locator('.doc-editor .ws-prose p').first();
  await typeAtEnd(page, first, ' AAA');
  await page.waitForTimeout(SAVE_MS + 300);
  await page.keyboard.type(' BBB');
  await treeLink(page, other.id).click();
  await page.waitForTimeout(2 * HOLD_MS + 2000);
  const { body_md } = await getItem(doc.id);
  assert(body_md.includes('AAA') && !body_md.includes('BBB'), `stored body ${show(body_md)}`);
  assert((await keptCopy(page, doc.id))?.includes('AAA BBB'), 'the copy of the text that was not saved is gone');
  await treeLink(page, doc.id).click();
  await keptOffered(page);
  await page.locator(`${NOTICE.kept} button`).first().click();
  await saved(page);
  assert((await getItem(doc.id)).body_md.includes('AAA BBB'), 'bringing the kept text back did not save it');
  return 'the copy stayed, was offered on return, and saved when brought back';
});

check('leave-saved', 'leaving while the autosave is on its way, nothing typed after it: no second save, no notice (slow line)', async () => {
  const doc = await createDoc('leave-saved', '문단 가.\n\n문단 나.\n');
  const other = await createDoc('leave-saved other', '다른 문서.\n');
  const { page, log } = await openDoc(doc.id, { holdSaves: true });
  await treeLink(page, other.id).waitFor();
  await typeAtEnd(page, page.locator('.doc-editor .ws-prose p').nth(1), ' AAA');
  await page.waitForTimeout(SAVE_MS + 300);
  await treeLink(page, other.id).click();
  // The tool edits the document as soon as that save has landed: the same text sent again on the
  // version of the save would be refused, and reported as not saved although it is on the server.
  await serverHas(async () => (await getItem(doc.id)).body_md, (body) => body.includes('문단 나. AAA'), 'the autosave did not land');
  await tool('doc_edit', { doc: doc.id, old_string: '문단 가.', new_string: '문단 가: 도구가 고침.' });
  await page.waitForTimeout(HOLD_MS + 1500);
  assert(writes(log).length === 1, `saves sent: ${show(writes(log).map((e) => [e.status, e.body]))}`);
  assert((await keptCopy(page, doc.id)) === null, 'a copy of the saved text is still kept');
  const toasts = await page.evaluate(() => [...document.querySelectorAll('.toast')].map((t) => t.textContent.trim()));
  assert(!toasts.some((t) => t.includes('저장')), `notices about the save: ${show(toasts)}`);
  await treeLink(page, doc.id).click();
  await page.locator('.doc-editor .ws-prose').waitFor();
  await textShown(page, '도구가 고침', 5000);
  const s = await ui(page);
  assert(s.text.includes('문단 나. AAA') && !s.kept && !s.conflict, `the document shows ${show(s.text)}, kept-draft notice ${s.kept}, conflict notice ${s.conflict}`);
  return 'one save, no kept copy, no notice';
});

check('leave-return', 'leaving and coming straight back while a save is on its way keeps the saved text (slow line)', async () => {
  const doc = await createDoc('leave-return', '문단 가.\n\n문단 나.\n');
  const other = await createDoc('leave-return other', '다른 문서.\n');
  const { page, log } = await openDoc(doc.id, { holdSaves: true });
  await treeLink(page, other.id).waitFor();
  await typeAtEnd(page, page.locator('.doc-editor .ws-prose p').nth(1), ' XXX');
  await page.waitForTimeout(SAVE_MS + 300);
  await treeLink(page, other.id).click();
  await page.waitForTimeout(250);
  await treeLink(page, doc.id).click();
  await page.waitForTimeout(3 * HOLD_MS + SAVE_MS + 2000);
  const { body_md } = await getItem(doc.id);
  const s = await ui(page);
  assert(body_md.includes('문단 나. XXX'), `the saved text was taken back: ${show(body_md)}`);
  assert(s.text?.includes('문단 나. XXX') && !s.conflict, `the screen shows ${show(s.text)}`);
  assert(writes(log).every((e) => e.body?.includes('XXX')), `a save without the typed text was sent: ${show(writes(log).map((e) => e.body))}`);
  return 'the text is on the server and on screen, nothing was sent without it';
});

// ---- run ----
const unknown = ONLY.filter((name) => !checks.some((c) => c.name === name));
if (unknown.length) {
  console.error(`WORKTRAIL_SYNC_ONLY: no check named ${unknown.join(', ')} (there are: ${checks.map((c) => c.name).join(', ')})`);
  process.exit(2);
}

const MIME = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8', '.svg': 'image/svg+xml', '.png': 'image/png', '.ico': 'image/x-icon', '.json': 'application/json', '.woff2': 'font/woff2' };
try {
  browser = await chromium.launch();
  // Wide enough for the properties panel beside the text.
  context = await browser.newContext({ viewport: { width: 1440, height: 900 }, locale: 'ko-KR', timezoneId: 'Asia/Seoul' });
  if (WEB) {
    // The app's own files come from the folder; everything the server answers itself goes through.
    await context.route(`${BASE}/**`, (route) => {
      const { pathname } = new URL(route.request().url());
      if (route.request().method() !== 'GET' || /^\/(api|mcp|files)(\/|$)/.test(pathname)) return route.fallback();
      const file = resolve(join(WEB, pathname));
      const hit = file.startsWith(WEB) && extname(file) && existsSync(file) ? file : pathname.startsWith('/assets/') ? null : join(WEB, 'index.html');
      if (!hit) return route.fulfill({ status: 404, body: 'not found' });
      return route.fulfill({ status: 200, contentType: MIME[extname(hit)] ?? 'application/octet-stream', body: readFileSync(hit) });
    });
  }

  let ready = false;
  try {
    const me = await rest('GET', '/me');
    const page = await context.newPage();
    await page.goto(`${BASE}/login`);
    await page.getByLabel('아이디').fill(USER);
    await page.getByLabel('비밀번호').fill(PASSWORD);
    await page.getByRole('button', { name: '로그인' }).click();
    await page.waitForURL((url) => !url.pathname.startsWith('/login'), { timeout: 15000 });
    await page.close();
    ready = true;
    record('login', true, `token and password accepted${me?.username ? ` (${me.username})` : ''}${WEB ? `, web UI from ${WEB}` : ''}`);
  } catch (e) {
    record('login', false, String(e?.message ?? e).split('\n')[0]);
  }

  for (const c of ready ? checks : []) {
    if (ONLY.length && !ONLY.includes(c.name)) continue;
    opened = [];
    let failure = null;
    let detail = '';
    try {
      detail = (await c.fn()) ?? '';
    } catch (e) {
      failure = String(e?.message ?? e).split('\n')[0];
    }
    record(`${c.name}: ${c.what}`, !failure, failure ?? detail);
    for (const { page, log } of opened) {
      if (failure && DEBUG) {
        for (const e of writes(log)) console.log(`       ${e.method} ${e.path} -> ${e.status ?? 'no answer'} if-match=${e.ifMatch ?? '-'} ${(e.body ?? '').slice(0, 140)}`);
      }
      await page.close().catch(() => {});
    }
  }
  if (ready) record('no page errors', pageErrors.length === 0, [...new Set(pageErrors)].join(' / '));
} catch (e) {
  record('script', false, String(e?.stack ?? e));
} finally {
  await browser?.close();
  // The test documents go to the trash: the ones made here and, by their title, any this run
  // made in a way that was not noted (titles carry the stamp of the run).
  try {
    const mine = `${PREFIX} ${RUN}`;
    const left = (await rest('GET', '/items?kind=page&lite=true')).items.filter((p) => made.includes(p.id) || p.title.startsWith(mine));
    for (const p of left) await rest('DELETE', `/items/${p.id}`);
    console.log(`\n${left.length} test documents moved to the trash (titles start with "${mine}")`);
  } catch (e) {
    console.log(`\ncould not move the test documents to the trash (titles start with "${PREFIX} ${RUN}"): ${e?.message ?? e}`);
  }
}

const failed = results.filter((r) => !r.ok);
console.log(`${results.length - failed.length}/${results.length} checks passed`);
process.exit(failed.length ? 1 : 0);
