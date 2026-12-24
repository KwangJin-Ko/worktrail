<script lang="ts">
  import TitleText from '../components/TitleText.svelte';
  import { isKorean, tr } from '../lib/i18n';
  import { APP_NAME } from '../lib/brand';
  // 문서: page tree + the body edited in its rendered form (EditorPane), with debounced autosave (If-Match).
  import { untrack } from 'svelte';
  import { MediaQuery } from 'svelte/reactivity';
  import { ApiError, api, errorText } from '../lib/api';
  import type { Item, ItemLite } from '../lib/types';
  import { fmtTime, fromWall, toIsoUtc, toWall, wallDateStr } from '../lib/time';
  import { codeOf, codeTagOf, itemHref, ownCodePart } from '../lib/labels';
  import { emojiInput } from '../lib/emoji-input';
  import { arrowInput } from '../lib/arrows';
  import { ownIcons } from '../lib/icons.svelte';
  import { hasTitleIcon } from '../lib/title-icons';
  import { ancestorIds, buildTree, canMove, dropZone, flattenTree, siblingsOf, subtreeIds } from '../lib/tree';
  import { planDrop } from '../lib/board';
  import { holdsTexts, leaveSaveBase, pendingText, repeatOnConflict, retryDelay, sameTitle, saveMayRetry, stampFollows, takeOver, textsMatch, type TakeOver, type TextPatch, type Texts } from '../lib/doc-sync';
  import { scrollToHeading } from '../lib/heading-links';
  import { navigate, router } from '../lib/router.svelte';
  import { toast, toastError, tz } from '../lib/stores.svelte';
  import EditorPane from '../components/EditorPane.svelte';
  import Icon from '../components/Icon.svelte';
  import PropertiesPanel from '../components/PropertiesPanel.svelte';
  import WorkStateControl from '../components/WorkStateControl.svelte';
  import RevisionsDialog from '../components/RevisionsDialog.svelte';
  import TrashDialog from '../components/TrashDialog.svelte';
  import StateBox from '../components/StateBox.svelte';
  import TagInput from '../components/TagInput.svelte';

  const SAVE_DELAY_MS = 900;
  const PROPS_KEY = 'worktrail.pages.props';
  const EXPANDED_KEY = 'worktrail.pages.expanded';
  const STASH_PREFIX = 'worktrail.pages.draft.';
  const norm = (s: string) => s.normalize('NFC');

  // The tree is the light list (no bodies); the body of the open page is fetched on its own.
  let pages = $state<ItemLite[] | null>(null);
  let loadError = $state<unknown>(null);
  const storedExpanded = readExpanded();
  let expanded = $state<Set<string>>(storedExpanded ?? new Set());
  let renamingId = $state<string | null>(null);
  let renameText = $state('');
  let dragId = $state<string | null>(null);
  let dropTarget = $state<string | null | undefined>(undefined); // undefined = none, null = root
  let dropWhere = $state<'before' | 'after' | 'inside'>('inside');
  let showHistory = $state(false);
  let showTrash = $state(false);
  // The properties are closed until asked for, so the text has the room. On a wide window they
  // stand beside it and stay as they were left; on a narrower one they lie over it.
  const wide = new MediaQuery('min-width: 1201px', true);
  /** One pane at a time: the list, or the document. */
  const phone = new MediaQuery('max-width: 760px', false);
  let propsBeside = $state(readPropsBeside());
  let propsOver = $state(false);
  const propsOpen = $derived(wide.current ? propsBeside : propsOver);
  function readPropsBeside(): boolean {
    try {
      return localStorage.getItem(PROPS_KEY) === '1';
    } catch {
      return false;
    }
  }
  function toggleProps(): void {
    if (!wide.current) {
      propsOver = !propsOver;
      return;
    }
    propsBeside = !propsBeside;
    try {
      localStorage.setItem(PROPS_KEY, propsBeside ? '1' : '0');
    } catch {
      /* storage unavailable */
    }
  }
  let creating = $state(false);
  let focusTitleFor = $state<string | null>(null);

  // ---- editing state of the open page ----
  let editId = $state<string | null>(null);
  let draftTitle = $state('');
  // The title is drawn with its icons while it is not being typed in.
  let titleFocused = $state(false);
  const titleDrawn = $derived(!titleFocused && hasTitleIcon(draftTitle, ownIcons()));
  let draftBody = $state('');
  // Body of the open page: 'loading' until GET /items/{id} answered; the editor is shown only when 'ready'.
  let bodyState = $state<'loading' | 'ready' | 'error'>('loading');
  let bodyError = $state<unknown>(null);
  // What the server has as far as we know; "dirty" is measured against this, not against the list.
  let baseTitle = '';
  let baseBody = '';
  // The server version (its updated_at) the base title and body are from. The open page is saved
  // on top of this one, not of whatever the list knows: the list also follows other fields, and a
  // text that was changed elsewhere has to meet a conflict instead of being written over.
  let textStamp: string | null = null;
  let syncing = false;
  let saveState = $state<'saved' | 'dirty' | 'saving' | 'error' | 'conflict'>('saved');
  let saveError = $state('');
  let savedAt = $state<string | null>(null);
  let conflict = $state<Item | null>(null);
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let inFlight = false;
  // A save the server never got (connection gone, server restarting) is sent again on its own.
  let failures = 0;
  let retrying = $state(false);
  /** The copy kept when a save failed, so that closing the tab meanwhile loses nothing. */
  let failedCopy: string | undefined;
  // Every opening of a page is a visit. A save belongs to the visit it was sent from: when the
  // page was left and opened again before the answer, the drafts and bases are those of the new
  // visit, and the answer is a version of the server like any other.
  let visit = 0;
  // The save that is running, or the one that ran last: of which page and visit, what it sent on
  // top of which version, and the server's answer (null: it failed). A save of a page that is
  // being left builds on this (see flush).
  interface Flight {
    id: string;
    visit: number;
    patch: TextPatch;
    on: string;
    saved: Item | null;
  }
  let flightDone: Promise<Flight | null> = Promise.resolve(null);
  // Where a word is being composed right now (Hangul, kana: the input method still holds its last
  // letters), from compositionstart to compositionend in the title or the body. Such a word is not
  // replaced by a version from elsewhere (takeOver in lib/doc-sync).
  let composingIn: EventTarget | null = null;
  let titleEl: HTMLInputElement | undefined = $state();
  let editorRef = $state<{ flush: () => void } | null>(null);
  // Edits of this page that could not be saved earlier (conflict, server unreachable, tab closed).
  let recovered = $state<Stash | null>(null);

  const currentId = $derived(router.route.param);
  const wantedTitle = $derived(router.route.query.get('title'));
  const wantedHeading = $derived(router.route.query.get('h'));
  /** The wanted title for which neither a document nor a number was found. */
  let codeMiss = $state<string | null>(null);
  const current = $derived(pages?.find((p) => p.id === currentId) ?? null);
  const tree = $derived(buildTree(pages ?? []));
  const rows = $derived(flattenTree(tree, expanded));
  // What a [[link]] may name: a title or a document number.
  const knownTitles = $derived(new Set((pages ?? []).flatMap((p) => (codeOf(p) ? [p.title, codeOf(p)] : [p.title]))));
  const parentOptions = $derived.by(() => {
    if (!current || !pages) return [];
    const blocked = subtreeIds(pages, current.id);
    return flattenTree(tree, new Set(pages.map((p) => p.id))).filter((n) => !blocked.has(n.item.id));
  });

  function readExpanded(): Set<string> | null {
    try {
      const raw = localStorage.getItem(EXPANDED_KEY);
      if (raw) return new Set(JSON.parse(raw) as string[]);
    } catch {
      /* storage unavailable or malformed */
    }
    return null;
  }

  // ---- unsaved drafts are never dropped silently ----
  // When a page is left (or the tab closes) with edits that are not on the server, they are kept
  // here per page id and offered back when the page is opened again. A successful save removes them.
  interface Stash {
    title?: string;
    body_md?: string;
    at: string;
  }
  const memoryStash = new Map<string, Stash>();
  /** Keeps a copy and returns its time, by which the save that covers it removes that copy and no later one. */
  function stashDraft(id: string, patch: TextPatch): string {
    const entry: Stash = { ...patch, at: new Date().toISOString() };
    memoryStash.set(id, entry);
    try {
      localStorage.setItem(STASH_PREFIX + id, JSON.stringify(entry));
    } catch {
      /* storage unavailable: the copy in memory still covers this visit */
    }
    return entry.at;
  }
  /** Remove the copy a save has covered: the one it knew of. A copy kept later holds newer text and stays. */
  function clearStashOf(id: string, keptAt: string | undefined): void {
    if (readStash(id)?.at === keptAt) clearStash(id);
  }
  function readStash(id: string): Stash | null {
    const inMemory = memoryStash.get(id);
    if (inMemory) return inMemory;
    try {
      const raw = localStorage.getItem(STASH_PREFIX + id);
      if (raw) return JSON.parse(raw) as Stash;
    } catch {
      /* storage unavailable or malformed */
    }
    return null;
  }
  function clearStash(id: string): void {
    memoryStash.delete(id);
    try {
      localStorage.removeItem(STASH_PREFIX + id);
    } catch {
      /* storage unavailable */
    }
  }
  function setExpanded(next: Set<string>): void {
    expanded = next;
    try {
      localStorage.setItem(EXPANDED_KEY, JSON.stringify([...next]));
    } catch {
      /* storage unavailable */
    }
  }
  function toggle(id: string): void {
    const next = new Set(expanded);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setExpanded(next);
  }

  async function load(): Promise<void> {
    loadError = null;
    try {
      const list = await api.listItemsLite({ kind: 'page' });
      // First visit: show the first level of the tree instead of one collapsed row.
      if (pages === null && storedExpanded === null && expanded.size === 0) {
        expanded = new Set(list.filter((p) => !p.parent_id).map((p) => p.id));
      }
      pages = list;
    } catch (e) {
      // Only the first load has nothing else to show. A reload also runs unasked (when the tab
      // is looked at again, and now and then): if one fails, the list that is there stays, and
      // the next reload brings the news.
      if (pages === null) loadError = e;
    }
  }
  $effect(() => {
    void load();
  });

  $effect(() => {
    document.title = current ? tr('{title} · 문서 · {app}', { title: current.title || tr('제목 없는 문서'), app: APP_NAME }) : tr('문서 · {app}', { app: APP_NAME });
  });

  // [[wiki link]] target: /pages?title=... resolves to the page with that title.
  $effect(() => {
    if (!pages || !wantedTitle || currentId) return;
    const hit = pages.find((p) => p.title === wantedTitle) ?? pages.find((p) => codeOf(p) === wantedTitle);
    if (hit) return navigate(`/pages/${encodeURIComponent(hit.id)}${wantedHeading ? `?h=${encodeURIComponent(wantedHeading)}` : ''}`, { replace: true });
    // Not a document: a number of something else, such as CC-12 (a Claude Code session).
    const wanted = wantedTitle;
    let gone = false;
    codeMiss = null;
    api.listItemsLite({ code: wanted }).then(
      (found) => {
        if (gone) return;
        const last = found.filter((i) => i.kind !== 'page').sort((a, b) => (b.start_at ?? '').localeCompare(a.start_at ?? ''))[0];
        if (last) navigate(itemHref(last), { replace: true });
        else codeMiss = wanted;
      },
      () => !gone && (codeMiss = wanted),
    );
    return () => {
      gone = true;
    };
  });

  $effect(() => {
    void currentId;
    propsOver = false;
  });

  // The documents tab opens on the first document of the tree (on a phone, on the list).
  $effect(() => {
    if (phone.current || !pages || currentId || wantedTitle || pages.length === 0) return;
    const first = rows[0]?.item;
    if (first) navigate(`/pages/${encodeURIComponent(first.id)}`, { replace: true });
  });

  // [[문서#제목]]: once the body is on screen, go to that heading and drop it from the address
  // (so the same link works again). The editor loads lazily: try for a few seconds.
  let docEl: HTMLElement | undefined = $state();
  $effect(() => {
    const heading = wantedHeading;
    const id = currentId;
    if (!heading || !id || editId !== id || bodyState !== 'ready' || !docEl) return;
    const root = docEl;
    let tries = 0;
    const timer = setInterval(() => {
      tries += 1;
      const done = scrollToHeading(root, heading);
      if (done || tries > 30) {
        clearInterval(timer);
        if (!done) toast(tr('‘{heading}’ 제목 줄을 찾지 못했습니다.', { heading }));
        navigate(`/pages/${encodeURIComponent(id)}`, { replace: true });
      }
    }, 100);
    return () => clearInterval(timer);
  });

  // Switch the drafts when another page is opened; flush the previous page first.
  $effect(() => {
    const id = currentId;
    const loaded = pages !== null;
    untrack(() => {
      if (!loaded || editId === id) return;
      flush();
      visit += 1;
      savesAgain();
      const page = pages?.find((p) => p.id === id) ?? null;
      editId = page ? page.id : null;
      draftTitle = page?.title ?? '';
      draftBody = '';
      baseTitle = norm(draftTitle);
      baseBody = '';
      textStamp = null;
      bodyState = 'loading';
      bodyError = null;
      recovered = null;
      if (page) void loadBody(page.id);
      saveState = 'saved';
      saveError = '';
      savedAt = null;
      conflict = null;
      if (page) {
        // Make sure the open page is visible in the tree.
        const next = new Set(expanded);
        for (const a of ancestorIds(pages ?? [], page.id)) next.add(a);
        if (next.size !== expanded.size) setExpanded(next);
      }
    });
  });

  /** Fetch the body of the page that was just opened. The title can already be edited meanwhile. */
  async function loadBody(id: string): Promise<void> {
    bodyState = 'loading';
    bodyError = null;
    try {
      const { item } = await api.getItem(id);
      if (editId !== id) return;
      // A title typed while loading stays in the draft. Do not step back behind a save that
      // finished while this GET was on its way.
      const known = pages?.find((p) => p.id === id);
      if (!known || Date.parse(item.updated_at) >= Date.parse(known.updated_at)) {
        replacePage(item);
        // The list may be older than this answer: a title that was not touched follows it.
        if (norm(draftTitle) === baseTitle) draftTitle = item.title;
        baseTitle = norm(item.title);
      }
      draftBody = item.body_md;
      baseBody = norm(item.body_md);
      textStamp = item.updated_at;
      bodyState = 'ready';
      offerStash(id);
    } catch (e) {
      if (editId !== id) return;
      bodyError = e;
      bodyState = 'error';
    }
  }
  /** Show the kept draft of this page if it still differs from what the server has. */
  function offerStash(id: string): void {
    const kept = readStash(id);
    if (!kept) return;
    const differs =
      (kept.body_md !== undefined && norm(kept.body_md) !== baseBody) ||
      (kept.title !== undefined && !sameTitle(kept.title, baseTitle));
    if (differs) recovered = kept;
    else clearStash(id);
  }
  function restoreStash(): void {
    if (!recovered) return;
    if (recovered.title !== undefined) draftTitle = recovered.title;
    if (recovered.body_md !== undefined) draftBody = recovered.body_md;
    recovered = null;
    // The copy stays until the save went through.
    onEdit();
  }
  function discardStash(): void {
    if (editId) clearStash(editId);
    recovered = null;
  }
  function toLite(item: Item | ItemLite): ItemLite {
    const { body_md: _body, facts: _facts, ...lite } = item as Item;
    return lite;
  }
  // The rules for what counts as unsaved, when a save may be repeated and when a version of the
  // server is taken over are in lib/doc-sync (with their tests); here they meet the state.
  const drafts = (): Texts => ({ title: draftTitle, body: draftBody });
  const bases = (): Texts => ({ title: baseTitle, body: baseBody });
  /** The fields that differ from what the server has, or null when nothing does. */
  function pendingPatch(): TextPatch | null {
    // Never a body before it was loaded: the draft is still empty then.
    return pendingText(drafts(), bases(), bodyState === 'ready');
  }
  /**
   * Whether something here is not on the server. The editor reports a change of a long document
   * only after a short pause in the typing: ask it first, so that no "nothing is unsaved" misses
   * the keys of the last moment.
   */
  function isDirty(): boolean {
    editorRef?.flush();
    return pendingPatch() !== null;
  }

  function replacePage(item: Item | ItemLite): void {
    if (!pages) return;
    const updated = toLite(item);
    const i = pages.findIndex((p) => p.id === updated.id);
    if (updated.deleted_at) {
      if (i >= 0) pages.splice(i, 1);
    } else if (i >= 0) pages[i] = updated;
    else pages.push(updated);
    // The same texts on a newer version (another field was changed): the open page is saved on top of that one.
    if (updated.id === editId && 'body_md' in item && bodyState === 'ready' && sameText(item) && (!textStamp || Date.parse(item.updated_at) > Date.parse(textStamp))) {
      textStamp = item.updated_at;
    }
  }
  /** Whether the server's title and body are the ones the drafts of the open page started from. */
  function sameText(item: Item): boolean {
    return textsMatch(item, bases());
  }
  /** The open page starts over from this version of the server; what was drafted here is dropped. */
  function adopt(item: Item): void {
    replacePage(item);
    // The same title stays in its box as it was typed: a space at its end is not on the server,
    // and the word that is to follow it must not be glued to the one before.
    if (!sameTitle(draftTitle, item.title)) draftTitle = item.title;
    draftBody = item.body_md;
    baseTitle = norm(item.title);
    baseBody = norm(draftBody);
    textStamp = item.updated_at;
    bodyState = 'ready';
  }
  /**
   * What to do with a version of the open page that came from the server: nothing, save on top
   * of it from now on, or start over from it (takeOver in lib/doc-sync).
   */
  function facing(item: Item): TakeOver {
    // Typing the editor has not reported yet is unsaved text too.
    editorRef?.flush();
    return takeOver({ draft: drafts(), base: bases(), bodyReady: bodyState === 'ready', stamp: textStamp, item, composing: composing() });
  }
  /** Whether a word is being composed in the title or the body (see composingIn). */
  function composing(): boolean {
    const at = composingIn;
    const now = document.activeElement;
    // An end that was never reported (the element went away meanwhile) does not count once the
    // focus is somewhere else.
    return at instanceof Node && !!now && now.contains(at);
  }
  /**
   * Save a title and/or a body on top of the version they were based on. When the server has a
   * newer version in which the texts being saved are still the ones they were based on (another
   * field was changed: a tag, the state, the place in the tree, here or in another tab), nothing
   * is written over and the save is repeated on top of that version.
   */
  async function patchText(id: string, patch: TextPatch, stamp: string, base: Texts): Promise<Item> {
    try {
      return await api.patchItem(id, patch, stamp);
    } catch (e) {
      const cur = e instanceof ApiError && e.code === 'conflict' ? e.current : undefined;
      // An earlier try did arrive and only its answer was lost: the text is there already.
      if (cur && holdsTexts(cur, patch)) return cur;
      if (cur && repeatOnConflict(patch, cur, base)) return await api.patchItem(id, patch, cur.updated_at);
      throw e;
    }
  }
  /**
   * Take over what was changed elsewhere: by Claude through its tools, in another tab, by a rename
   * that rewrote links in this document. Only while nothing here is unsaved: an unsaved edit meets
   * the change at its save. True when the open page was replaced.
   */
  async function syncOpen(): Promise<boolean> {
    const id = editId;
    if (!id || syncing || bodyState !== 'ready' || inFlight || saveState === 'conflict' || isDirty()) return false;
    syncing = true;
    try {
      const { item } = await api.getItem(id);
      if (editId !== id || bodyState !== 'ready' || inFlight) return false;
      const what = facing(item);
      // The same texts on a newer version: replacePage moves the version the next save goes on top of.
      if (what === 'restamp') replacePage(item);
      if (what !== 'adopt') return false;
      adopt(item);
      savedAt = null;
      return true;
    } catch {
      // The open document is as it was; the next save says so if it is behind.
      return false;
    } finally {
      syncing = false;
    }
  }
  // Changes made elsewhere reach the open document without a reload: when the tab is looked at
  // again, and every few seconds while it is in view (Claude may be editing it right now).
  const SYNC_MS = 5000;
  $effect(() => {
    let last = 0;
    let ticks = 0;
    const list = async (): Promise<void> => {
      if (!dragId && !renamingId && !creating) await load();
    };
    const back = (): void => {
      if (document.visibilityState !== 'visible' || Date.now() - last < 1000) return;
      last = Date.now();
      void list().then(() => syncOpen());
    };
    const timer = setInterval(() => {
      if (document.visibilityState !== 'visible') return;
      ticks += 1;
      // New and renamed documents show up in the list: at once after a change here, else now and then.
      void syncOpen().then((changed) => (changed || ticks % 6 === 0 ? list() : undefined));
    }, SYNC_MS);
    document.addEventListener('visibilitychange', back);
    window.addEventListener('focus', back);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', back);
      window.removeEventListener('focus', back);
    };
  });

  function onEdit(): void {
    if (saveState !== 'conflict') saveState = 'dirty';
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => void save(), SAVE_DELAY_MS);
  }

  /** Save the open page now. `overwrite` uses the conflicting server version as the If-Match base. */
  async function save(overwrite = false): Promise<void> {
    editorRef?.flush();
    clearTimeout(saveTimer);
    const id = editId;
    const page = pages?.find((p) => p.id === id);
    if (!id || !page) return;
    if (inFlight) {
      // A save is running; try again right after it so the newest text is not left behind.
      saveTimer = setTimeout(() => void save(overwrite), 200);
      return;
    }
    if (saveState === 'conflict' && !overwrite) return;
    const patch = pendingPatch();
    if (!patch) {
      if (saveState !== 'conflict') saveState = 'saved';
      // Typed back to what the server has: the copy of the failed save is of no use any more.
      if (failedCopy) clearStashOf(id, failedCopy);
      savesAgain();
      return;
    }
    inFlight = true;
    saveState = 'saving';
    // "Overwrite with mine" goes on top of the version the conflict was shown for, and is not repeated.
    const forced = overwrite && conflict ? conflict.updated_at : null;
    const on = forced ?? textStamp ?? page.updated_at;
    // A copy that is kept now is covered by this save; one kept while it is on its way holds newer text.
    const keptAt = readStash(id)?.at;
    const during = visit;
    let done: (flight: Flight) => void = () => {};
    let saved: Item | null = null;
    flightDone = new Promise<Flight>((resolve) => (done = resolve));
    try {
      const updated = forced ? await api.patchItem(id, patch, on) : await patchText(id, patch, on, bases());
      saved = updated;
      if (editId === id) savesAgain();
      replacePage(updated);
      clearStashOf(id, keptAt);
      if (editId === id && visit !== during) {
        // The page was left and opened again while this save was on its way. The bases are those
        // of the new visit (its body may have been loaded before the save landed): moving them to
        // what was sent would make the text on screen look like an edit that takes it back.
        if (facing(updated) === 'adopt') adopt(updated);
      } else if (editId === id) {
        // What was typed while the request was on its way has to count below: a draft with keys
        // the editor has not reported yet is not one that may follow the server.
        editorRef?.flush();
        recovered = null;
        if (patch.title !== undefined) {
          baseTitle = patch.title;
          void load();
        } else if (sameTitle(draftTitle, baseTitle)) {
          // Not saved here and not being typed: it follows what the server has (a rename
          // elsewhere). The same title stays in its box as it was typed (a space at its end).
          if (!sameTitle(draftTitle, updated.title)) draftTitle = updated.title;
          baseTitle = norm(updated.title);
        }
        if (patch.body_md !== undefined) baseBody = patch.body_md;
        else if (bodyState === 'ready' && norm(draftBody) === baseBody && !composing()) {
          // (not under a word that is still being composed: see composingIn)
          draftBody = updated.body_md;
          baseBody = norm(updated.body_md);
        }
        // The version follows only together with the texts. A text that was not part of this
        // save and was changed elsewhere while its draft was being typed keeps the old version:
        // its own save is refused then and ends as a conflict, instead of writing over the change.
        if (stampFollows(patch, updated, bases())) textStamp = updated.updated_at;
        conflict = null;
        savedAt = updated.updated_at;
        saveState = isDirty() ? 'dirty' : 'saved';
        if (saveState === 'dirty') onEdit();
      }
    } catch (e) {
      if (editId !== id || visit !== during) {
        // (flush() kept a copy when the page was left, and says what became of it)
        toastError(e, tr('이전 문서를 저장하지 못했습니다.'));
      } else if (e instanceof ApiError && e.code === 'conflict' && e.current) {
        conflict = e.current;
        saveState = 'conflict';
      } else {
        saveState = 'error';
        saveError = errorText(e);
        // (a copy that is being offered back is not written over)
        if (!recovered) failedCopy = stashDraft(id, pendingPatch() ?? patch);
        retrying = saveMayRetry(e instanceof ApiError ? e.status : 0);
        if (retrying) saveTimer = setTimeout(() => void save(), retryDelay(failures++));
      }
    } finally {
      inFlight = false;
      done({ id, visit: during, patch, on, saved });
    }
  }

  function savesAgain(): void {
    failures = 0;
    retrying = false;
    failedCopy = undefined;
  }
  /** The connection is back: do not wait for the next try. */
  function ononline(): void {
    if (saveState === 'error') void save();
  }

  /**
   * Fire-and-forget save of pending edits (used when leaving a page). Waits for a running save first.
   * Until the server has the text it is kept as a stash, so a conflict or a dropped connection at
   * this moment cannot lose it.
   */
  function flush(): void {
    editorRef?.flush();
    clearTimeout(saveTimer);
    const id = editId;
    const patch = pendingPatch();
    if (!id || !patch) return;
    const name = norm(draftTitle) || tr('제목 없는 문서');
    const keptAt = stashDraft(id, patch);
    if (saveState === 'conflict') {
      toast(tr('‘{name}’ 의 수정은 충돌 때문에 저장되지 않았습니다. 내용은 보관해 두었고, 그 문서를 다시 열면 되살릴 수 있습니다.', { name }), 'error');
      return;
    }
    // As they are now: by the time the save is sent, another page may be open.
    const stamp = textStamp;
    const base = bases();
    const flying = inFlight;
    const during = visit;
    void flightDone.then((flown) => {
      const page = pages?.find((p) => p.id === id);
      if (!page) return;
      // A save of this visit that was on its way and went through has moved the version to its
      // answer. After one that failed, the list is no measure: it may already know the version
      // that made it fail, and on top of that one this text would write over what was changed
      // elsewhere. leaveSaveBase picks the version; the server refuses what is behind.
      const mine = flying && flown?.id === id && flown.visit === during ? flown : null;
      if (mine?.saved && holdsTexts(mine.saved, patch)) {
        // Nothing was typed after that save was sent: it stored all of it.
        clearStashOf(id, keptAt);
        if (editId === id && recovered?.at === keptAt) recovered = null;
        return;
      }
      const on = leaveSaveBase({ patch, flight: mine, stamp, base, listed: page.updated_at });
      patchText(id, patch, on.stamp, on.base).then(
        (updated) => {
          replacePage(updated);
          clearStashOf(id, keptAt);
          if (editId === id) {
            // The owner came back before this save had finished: the body loaded meanwhile may be the old one.
            if (recovered?.at === keptAt) recovered = null;
            if (facing(updated) === 'adopt') adopt(updated);
          }
        },
        (e) => {
          toastError(e, tr('‘{name}’ 저장 실패. 수정한 내용은 보관해 두었고, 그 문서를 다시 열면 되살릴 수 있습니다.', { name }));
          if (editId === id && bodyState === 'ready') offerStash(id);
        },
      );
    });
  }

  // Leaving the view (another route) also flushes.
  $effect(() => () => untrack(flush));

  function takeServerVersion(): void {
    if (!conflict) return;
    clearStash(conflict.id);
    recovered = null;
    adopt(conflict);
    conflict = null;
    saveState = 'saved';
  }

  async function createPage(parentId: string | null, title = tr('제목 없는 문서')): Promise<void> {
    if (creating) return;
    creating = true;
    try {
      const created = await api.createItem({ kind: 'page', title, body_md: '', parent_id: parentId });
      replacePage(created);
      if (parentId) setExpanded(new Set([...expanded, parentId]));
      focusTitleFor = created.id;
      navigate(`/pages/${encodeURIComponent(created.id)}`);
    } catch (e) {
      toastError(e, tr('문서를 만들지 못했습니다.'));
    } finally {
      creating = false;
    }
  }

  /** A heading of the open document becomes a document below it; true when the heading may link to it. */
  async function createSubpage(heading: string): Promise<boolean> {
    const parent = current;
    const title = heading.normalize('NFC').trim();
    if (!parent || !title) return false;
    if (pages?.some((p) => p.title === title)) {
      toast(tr('‘{title}’ 문서가 이미 있어서 그 문서로 연결했습니다.', { title }));
      return true;
    }
    try {
      replacePage(await api.createItem({ kind: 'page', title, body_md: '', parent_id: parent.id }));
      setExpanded(new Set([...expanded, parent.id]));
      toast(tr('하위 문서 ‘{title}’ 을(를) 만들었습니다.', { title }));
      return true;
    } catch (e) {
      toastError(e, tr('문서를 만들지 못했습니다.'));
      return false;
    }
  }

  function startRename(page: ItemLite): void {
    renamingId = page.id;
    renameText = page.title;
  }

  async function commitRename(): Promise<void> {
    const id = renamingId;
    const page = pages?.find((p) => p.id === id);
    renamingId = null;
    if (!id || !page) return;
    const title = norm(renameText.trim());
    if (title === page.title) return;
    if (id === editId) {
      // The open page saves its title through the normal autosave path.
      draftTitle = title;
      void save();
      return;
    }
    try {
      replacePage(await api.patchItem(id, { title }, page.updated_at));
      void afterRename();
    } catch (e) {
      toastError(e, tr('이름을 바꾸지 못했습니다.'));
    }
  }
  /**
   * A new title is followed by the links to that document: the server rewrote [[old title]] in
   * the documents that had it. Take over their new state, and the new text of the open one.
   */
  async function afterRename(): Promise<void> {
    await load();
    await syncOpen();
  }

  async function movePage(id: string, parentId: string | null): Promise<void> {
    const page = pages?.find((p) => p.id === id);
    if (!pages || !page || page.parent_id === parentId) return;
    if (!canMove(pages, id, parentId)) {
      toast(tr('문서를 자기 자신이나 하위 문서 아래로 옮길 수 없습니다.'), 'error');
      return;
    }
    try {
      // parent_id only, so a pending body edit of the open page is not sent with a stale base.
      const updated = await api.patchItem(id, { parent_id: parentId });
      replacePage(updated);
      void refreshCodes();
      if (parentId) setExpanded(new Set([...expanded, parentId]));
    } catch (e) {
      toastError(e, tr('문서를 옮기지 못했습니다.'));
    }
  }

  /** Put a page at `index` among the children of `parentId` (counted without the page itself). */
  async function placePage(id: string, parentId: string | null, index: number): Promise<void> {
    const page = pages?.find((p) => p.id === id);
    if (!pages || !page) return;
    if (!canMove(pages, id, parentId)) {
      toast(tr('문서를 자기 자신이나 하위 문서 아래로 옮길 수 없습니다.'), 'error');
      return;
    }
    const siblings = siblingsOf(pages, parentId, id);
    const card = (p: ItemLite) => ({ id: p.id, sort_key: p.sort_key, work_state_at: null });
    const changes = planDrop(siblings.map(card), card(page), index, false);
    const reparent = (page.parent_id ?? null) !== parentId;
    if (reparent && !changes.some((c) => c.id === id)) changes.push({ id, sort_key: page.sort_key as number });
    try {
      for (const c of changes) {
        const patch: { sort_key?: number; parent_id?: string | null } = {};
        if (c.sort_key !== null && c.sort_key !== undefined) patch.sort_key = c.sort_key;
        if (c.id === id && reparent) patch.parent_id = parentId;
        if (Object.keys(patch).length > 0) replacePage(await api.patchItem(c.id, patch));
      }
      if (parentId) setExpanded(new Set([...expanded, parentId]));
      if (reparent) void refreshCodes();
    } catch (e) {
      toastError(e, tr('순서를 바꾸지 못했습니다.'));
      void load();
    }
  }
  function dropOnRow(targetId: string, where: 'before' | 'after' | 'inside'): void {
    const id = dragId;
    const target = pages?.find((p) => p.id === targetId);
    if (!id || !pages || !target || id === targetId) return;
    if (where === 'inside') return void movePage(id, targetId);
    const parent = target.parent_id && pages.some((p) => p.id === target.parent_id) ? target.parent_id : null;
    const siblings = siblingsOf(pages, parent, id);
    const at = siblings.findIndex((p) => p.id === targetId);
    void placePage(id, parent, where === 'before' ? at : at + 1);
  }

  /** Document numbers are handed out by the server along the tree: take them over after a change. */
  async function refreshCodes(): Promise<void> {
    try {
      const fresh = new Map((await api.listItemsLite({ kind: 'page' })).map((p) => [p.id, p.props]));
      pages = (pages ?? []).map((p) => (fresh.has(p.id) ? { ...p, props: fresh.get(p.id)! } : p));
    } catch {
      // the numbers show up with the next load
    }
  }

  /** The number prefix of a top-level document; the documents below follow (the server renumbers them). */
  async function setDocCode(raw: string): Promise<void> {
    const page = current;
    if (!page) return;
    const code = raw.trim();
    if (code === codeOf(page)) return;
    try {
      replacePage(await api.patchItem(page.id, { props: { ...(page.props ?? {}), code: code || null } }));
      await refreshCodes();
    } catch (e) {
      toastError(e, tr('문서 번호를 저장하지 못했습니다.'));
    }
  }
  /** A word of its own for a document below another, in place of its number ('' = numbered again). */
  async function setDocTag(raw: string): Promise<void> {
    const page = current;
    if (!page) return;
    const tag = raw.trim();
    if (tag === codeTagOf(page)) return;
    try {
      replacePage(await api.patchItem(page.id, { props: { ...(page.props ?? {}), code_tag: tag || null } }));
      await refreshCodes();
    } catch (e) {
      toastError(e, tr('문서 번호를 저장하지 못했습니다.'));
      // put the stored value back into the box
      pages = [...(pages ?? [])];
    }
  }
  /** The number column of the list is as wide as 8 characters; a longer number is cut. */
  const shortCode = (code: string): string => ([...code].length > 8 ? `${[...code].slice(0, 8).join('')}…` : code);
  const anyCode = $derived((pages ?? []).some((p) => codeOf(p) !== ''));
  const parentCodeOf = (p: { parent_id: string | null }): string => codeOf((pages ?? []).find((x) => x.id === p.parent_id));
  const dateOfIso = (iso: string | null | undefined): string => (iso ? wallDateStr(toWall(iso, tz())) : '');
  async function setPeriod(field: 'start_at' | 'end_at', value: string): Promise<void> {
    const page = current;
    if (!page) return;
    const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
    // The end is the last minute of its day, so a one-day period is valid.
    const iso = m ? toIsoUtc(fromWall({ y: +m[1], m: +m[2], d: +m[3], h: field === 'end_at' ? 23 : 0, mi: field === 'end_at' ? 59 : 0, s: 0 }, tz())) : null;
    try {
      replacePage(await api.patchItem(page.id, { [field]: iso, all_day: true }));
    } catch (e) {
      toastError(e, tr('기간을 저장하지 못했습니다.'));
    }
  }

  async function deletePage(page: ItemLite): Promise<void> {
    if (!pages) return;
    // The server moves the whole subtree to the trash together and restores it together.
    const gone = subtreeIds(pages, page.id);
    const below = gone.size - 1;
    const name = page.title || tr('제목 없는 문서');
    if (below > 0 && !confirm(tr('‘{name}’ 와 그 아래 문서 {n}개를 함께 삭제할까요?\n휴지통에서 되살릴 수 있습니다.', { name, n: below }))) return;
    try {
      if (editId && gone.has(editId)) {
        clearTimeout(saveTimer);
        editId = null;
      }
      await api.deleteItem(page.id);
      for (const id of gone) clearStash(id);
      pages = pages.filter((p) => !gone.has(p.id));
      if (currentId && gone.has(currentId)) navigate('/pages', { replace: true });
      toast(below > 0 ? tr('‘{name}’ 와 하위 문서 {n}개를 삭제했습니다.', { name, n: below }) : tr('‘{name}’ 삭제했습니다.', { name }), 'info', 5000, {
        label: tr('되돌리기'),
        run: () => {
          // Restore answers with the top item only; reload the list to get the sub-pages back too.
          api.restoreItem(page.id).then(
            (restored) => (below > 0 ? load() : replacePage(restored)),
            (e) => toastError(e, tr('되돌리지 못했습니다.')),
          );
        },
      });
    } catch (e) {
      toastError(e, tr('삭제하지 못했습니다.'));
    }
  }

  function onkeydown(e: KeyboardEvent): void {
    // The editor handles Ctrl+S itself when it has the focus (and marks the event as handled).
    if ((e.ctrlKey || e.metaKey) && e.key === 's' && current && !e.defaultPrevented) {
      e.preventDefault();
      void save();
    }
  }
  function onbeforeunload(e: BeforeUnloadEvent): void {
    if (editId && (isDirty() || inFlight)) {
      // A copy in localStorage, in case the tab closes before the save lands; the save removes it.
      const patch = pendingPatch();
      if (patch) stashDraft(editId, patch);
      // The page is not left yet, and the owner may answer "stay": the ordinary save, which
      // moves the bases and the version with its answer (flush() is for a page that is left).
      void save();
      e.preventDefault();
    }
  }

  function renameKeydown(e: KeyboardEvent): void {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Enter') {
      e.preventDefault();
      void commitRename();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      renamingId = null;
    }
  }
  function focusSelect(node: HTMLInputElement): void {
    node.focus();
    node.select();
  }
  /** Enter in the title goes on to the body, also when the editor is still loading. */
  function titleKeydown(e: KeyboardEvent): void {
    if (e.key !== 'Enter' || e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
    e.preventDefault();
    let tries = 0;
    const go = (): void => {
      if (document.activeElement !== titleEl) return;
      const body = docEl?.querySelector<HTMLElement>('.ProseMirror, .cm-content, textarea');
      if (body) body.focus();
      else if (++tries < 30) setTimeout(go, 100);
    };
    go();
  }
  // A page that was just created opens with its title selected, ready to be typed over.
  $effect(() => {
    if (focusTitleFor && focusTitleFor === editId && titleEl) {
      titleEl.focus();
      titleEl.select();
      focusTitleFor = null;
    }
  });
</script>

<svelte:window {onkeydown} {onbeforeunload} {ononline} />

{#snippet periodField(doc: ItemLite)}
  <span class="period" title={tr('이 문서가 다루는 일의 기간')}>
    <span class="label">{tr('기간')}</span>
    <input class="input" type="date" value={dateOfIso(doc.start_at)} max={dateOfIso(doc.end_at) || undefined} onchange={(e) => setPeriod('start_at', e.currentTarget.value)} aria-label={tr('시작일')} />
    <span class="faint">~</span>
    <input class="input" type="date" value={dateOfIso(doc.end_at)} min={dateOfIso(doc.start_at) || undefined} onchange={(e) => setPeriod('end_at', e.currentTarget.value)} aria-label={tr('종료일')} />
  </span>
{/snippet}
<!-- Number, parent and period: in the head, on a phone in the properties. -->
{#snippet placeFields(doc: ItemLite)}
    {#if doc.parent_id === null}
      <label class="docno" title={tr('문서 번호의 머리글입니다. 하위 문서는 여기에 -1, -1-2 처럼 이어서 번호가 붙습니다.')}>
        <span class="label">{tr('번호')}</span>
        <input
          class="input"
          value={codeOf(doc)}
          placeholder={tr('예: TRIP')}
          maxlength="24"
          onkeydown={(e) => e.key === 'Enter' && e.currentTarget.blur()}
          onchange={(e) => setDocCode(e.currentTarget.value)}
          aria-label={tr('문서 번호 머리글')}
        />
      </label>
    {:else}
      {@const up = parentCodeOf(doc)}
      {@const own = ownCodePart(codeOf(doc), up)}
      <label class="docno" title={tr('상위 문서 번호 뒤에 이어지는 부분입니다. 비워 두면 숫자가 자동으로 붙고, 글자를 적으면 그 글자가 붙습니다.')}>
        <span class="label">{tr('번호')}</span>
        {#if up}<span class="code docno-fixed">{up}-</span>{/if}
        {#key `${doc.id}:${codeOf(doc)}`}
          <input
            class="input"
            value={codeTagOf(doc)}
            placeholder={codeTagOf(doc) ? '' : own || tr('예: 설계')}
            maxlength="24"
            onkeydown={(e) => e.key === 'Enter' && e.currentTarget.blur()}
            onchange={(e) => setDocTag(e.currentTarget.value)}
            aria-label={tr('이 문서의 번호 (비우면 자동 숫자)')}
          />
        {/key}
      </label>
    {/if}
    <label class="parent">
      <span class="label">{tr('상위 문서')}</span>
      <select class="select" value={doc.parent_id ?? ''} onchange={(e) => movePage(doc.id, e.currentTarget.value || null)}>
        <option value="">{tr('없음 (최상위)')}</option>
        {#each parentOptions as n (n.item.id)}
          <option value={n.item.id}>{'  '.repeat(n.depth)}{n.item.title || tr('제목 없는 문서')}</option>
        {/each}
      </select>
    </label>
{/snippet}

<div class="pages" class:reading={!!(currentId || wantedTitle)}>
  <aside class="tree" aria-label={tr('문서 목록')}>
    <div class="tree-head">
      <strong>{isKorean ? '문서' : 'Documents'}</strong>
      <span class="faint">{pages?.length ?? ''}</span>
      <span class="spacer"></span>
      <button class="btn small" onclick={() => createPage(null)} disabled={creating || pages === null}>
        <Icon name="plus" size={12} />{tr('새 문서')}
      </button>
    </div>

    {#if loadError}
      <StateBox kind="error" title={tr('문서 목록을 불러오지 못했습니다')} error={loadError} onretry={load} />
    {:else if pages === null}
      <StateBox kind="loading" />
    {:else if pages.length === 0}
      <div class="tree-empty muted">
        <p>{tr('아직 문서가 없습니다.')}</p>
        <button class="btn small" onclick={() => createPage(null)}><Icon name="plus" size={12} />{tr('첫 문서 만들기')}</button>
      </div>
    {:else}
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <ul
        class="nodes"
        class:droproot={dropTarget === null}
        ondragover={(e) => {
          if (dragId) {
            e.preventDefault();
            dropTarget = null;
          }
        }}
        ondragleave={() => (dropTarget = undefined)}
        ondrop={(e) => {
          e.preventDefault();
          if (dragId) void movePage(dragId, null);
          dragId = null;
          dropTarget = undefined;
        }}
      >
        {#each rows as node (node.item.id)}
          {@const page = node.item}
          <li
            class="node"
            class:active={page.id === currentId}
            class:drop={dropTarget === page.id && dropWhere === 'inside'}
            class:drop-before={dropTarget === page.id && dropWhere === 'before'}
            class:drop-after={dropTarget === page.id && dropWhere === 'after'}
            style:padding-left={`${6 + node.depth * 14}px`}
            draggable={renamingId !== page.id}
            ondragstart={(e) => {
              dragId = page.id;
              e.dataTransfer?.setData('text/plain', page.id);
              if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
            }}
            ondragend={() => {
              dragId = null;
              dropTarget = undefined;
            }}
            ondragover={(e) => {
              if (!dragId || !pages || dragId === page.id) return;
              const box = e.currentTarget.getBoundingClientRect();
              let where = dropZone(box.top, box.height, e.clientY);
              // Onto itself or its own subtree it can only go beside, never inside.
              if (where === 'inside' && !canMove(pages, dragId, page.id)) where = e.clientY < box.top + box.height / 2 ? 'before' : 'after';
              const parent = where === 'inside' ? page.id : (page.parent_id ?? null);
              if (!canMove(pages, dragId, parent)) return;
              e.preventDefault();
              e.stopPropagation();
              dropTarget = page.id;
              dropWhere = where;
            }}
            ondrop={(e) => {
              e.preventDefault();
              e.stopPropagation();
              if (dragId && dropTarget === page.id) dropOnRow(page.id, dropWhere);
              dragId = null;
              dropTarget = undefined;
            }}
          >
            {#if node.children.length > 0}
              <button class="twisty" onclick={() => toggle(page.id)} aria-expanded={expanded.has(page.id)} aria-label={expanded.has(page.id) ? tr('{title} 하위 문서 접기', { title: page.title }) : tr('{title} 하위 문서 펼치기', { title: page.title })}>
                <Icon name={expanded.has(page.id) ? 'down' : 'right'} size={10} />
              </button>
            {:else}
              <span class="twisty none"></span>
            {/if}
            {#if renamingId === page.id}
              <input class="rename" use:emojiInput use:arrowInput bind:value={renameText} onblur={commitRename} onkeydown={renameKeydown} use:focusSelect aria-label={tr('문서 이름')} />
            {:else}
              <a href={`/pages/${encodeURIComponent(page.id)}`} ondblclick={() => startRename(page)} title={page.title}>
                {#if anyCode}<span class="code tree-code" title={codeOf(page)}>{shortCode(ownCodePart(codeOf(page), parentCodeOf(page)))}</span>{/if}<span class="tree-title"><TitleText text={page.title || tr('제목 없는 문서')} /></span>
              </a>
              <span class="node-tools">
                <button onclick={() => createPage(page.id)} title={tr('하위 문서 추가')} aria-label={tr('{title} 아래에 하위 문서 추가', { title: page.title })}><Icon name="plus" size={12} /></button>
                <button onclick={() => startRename(page)} title={tr('이름 바꾸기')} aria-label={tr('{title} 이름 바꾸기', { title: page.title })}><Icon name="edit" size={12} /></button>
                <button onclick={() => deletePage(page)} title={tr('삭제')} aria-label={tr('{title} 삭제', { title: page.title })}><Icon name="trash" size={12} /></button>
              </span>
            {/if}
          </li>
        {/each}
      </ul>
      <p class="tree-hint faint">{tr('끌어서 문서 위에 놓으면 그 아래로 들어가고, 문서 사이에 놓으면 순서가 바뀝니다. 빈 곳에 놓으면 최상위로 갑니다.')}</p>
    {/if}
    {#if pages !== null}
      <button class="trash-open" onclick={() => (showTrash = true)}><Icon name="trash" size={13} />{tr('휴지통')}</button>
    {/if}
  </aside>

  <section class="doc" oncompositionstart={(e) => (composingIn = e.target)} oncompositionend={() => (composingIn = null)}>
    {#if pages === null && !loadError}
      <StateBox kind="loading" title={tr('문서 불러오는 중…')} />
    {:else if current && editId === current.id}
      <header class="doc-head">
        <!-- A text box cannot hold a picture: while it is not being typed in, a title with an
             icon is drawn over it. -->
        {#if phone.current}<a class="back" href="/pages"><Icon name="left" size={12} />{tr('문서 목록')}</a>{/if}
        <div class="title-box" class:drawn={titleDrawn}>
          <input
            class="title"
            bind:value={draftTitle}
            oninput={onEdit}
            onkeydown={titleKeydown}
            onfocus={() => (titleFocused = true)}
            onblur={() => (titleFocused = false)}
            placeholder={tr('제목 없는 문서')}
            aria-label={tr('문서 제목')}
            bind:this={titleEl}
            use:emojiInput
            use:arrowInput
          />
          {#if titleDrawn}<div class="title title-drawn" aria-hidden="true"><TitleText text={draftTitle} /></div>{/if}
        </div>
        <div class="doc-meta">
          {#if !phone.current}{@render placeFields(current)}{/if}
          <WorkStateControl
            value={current.work_state}
            onchange={async (work_state) => {
              try {
                // One field, merged by the server; the body keeps its own If-Match cycle.
                replacePage(await api.patchItem(current.id, { work_state }));
              } catch (e) {
                toastError(e, tr('진행 상태를 저장하지 못했습니다.'));
              }
            }}
          />
          {#if !phone.current}{@render periodField(current)}{/if}
          <div class="tags">
            <TagInput
              compact
              value={current.tags}
              onchange={async (tags) => {
                try {
                  // Tags only: the server merges the patch, and the body keeps its own If-Match cycle.
                  replacePage(await api.patchItem(current.id, { tags }));
                } catch (e) {
                  toastError(e, tr('태그를 저장하지 못했습니다.'));
                }
              }}
            />
          </div>
          <span class="spacer"></span>
          <span class={`save ${saveState}`} aria-live="polite">
            {#if saveState === 'saving'}
              {tr('저장 중…')}
            {:else if saveState === 'dirty'}
              {tr('변경됨 · 곧 저장')}
            {:else if saveState === 'error'}
              {retrying ? tr('저장 실패: {error} 연결되면 자동으로 다시 저장합니다.', { error: saveError }) : tr('저장 실패: {error}', { error: saveError })}
              <button class="btn small" onclick={() => save()}>{tr('다시 시도')}</button>
            {:else if saveState === 'conflict'}
              {tr('충돌')}
            {:else}
              <Icon name="check" size={12} />{savedAt ? tr('저장됨 {time}', { time: fmtTime(savedAt, tz()) }) : tr('저장됨')}
            {/if}
          </span>
          <button class="btn ghost small history" onclick={() => (showHistory = true)} title={tr('수정 이력과 복원')}><Icon name="history" size={13} />{tr('이력')}</button>
          <button class="btn ghost small" class:on={propsOpen} aria-expanded={propsOpen} onclick={toggleProps} title={phone.current ? undefined : tr('프로젝트, 만든 때, 삭제')}><Icon name="props" size={13} />{tr('속성')}</button>
        </div>
        {#if recovered}
          <div class="conflict recovered" role="alert">
            <span>
              {tr('이 문서에 저장하지 못한 수정이 보관되어 있습니다 ({time} 에 쓰던 내용).', { time: fmtTime(recovered.at, tz()) })}
            </span>
            <button class="btn small" onclick={restoreStash}>{tr('보관한 내용 되살리기')}</button>
            <button class="btn small" onclick={discardStash}>{tr('버리기')}</button>
          </div>
        {/if}
        {#if saveState === 'conflict' && conflict}
          <div class="conflict" role="alert">
            <span>{tr('이 문서가 다른 곳에서 먼저 수정되어 자동 저장을 멈췄습니다.')}</span>
            <button class="btn small" onclick={takeServerVersion}>{tr('바뀐 내용 불러오기 (내 수정 버림)')}</button>
            <button class="btn small" onclick={() => save(true)}>{tr('내 내용으로 덮어쓰기')}</button>
          </div>
        {/if}
      </header>
      <div class="doc-editor" bind:this={docEl}>
        {#if bodyState === 'error'}
          <StateBox kind="error" title={tr('본문을 불러오지 못했습니다')} error={bodyError} onretry={() => loadBody(current.id)} />
        {:else if bodyState === 'loading'}
          <StateBox kind="loading" title={tr('본문 불러오는 중…')} />
        {:else}
        {#key current.id}
          <EditorPane
            bind:this={editorRef}
            value={draftBody}
            onchange={(v) => {
              draftBody = v;
              onEdit();
            }}
            onsave={() => save()}
            {knownTitles}
            foldKey={current.id}
            onsubpage={createSubpage}
            storageKey="worktrail.editor.page"
            ariaLabel={tr('문서 본문')}
            placeholder={tr('내용을 쓰세요. # 제목, - 목록, [ ] 할 일, ``` 코드처럼 입력하면 바로 서식이 됩니다. [[다른 문서 제목]] 으로 문서를 연결합니다.')}
          />
        {/key}
        {/if}
      </div>
    {:else if currentId && pages}
      <StateBox kind="empty" title={tr('문서를 찾을 수 없습니다')}>
        <span>{tr('삭제되었거나 주소가 잘못되었습니다.')}</span>
        <a class="btn small" href="/pages">{tr('문서 목록으로')}</a>
      </StateBox>
    {:else if wantedTitle && pages && codeMiss === wantedTitle}
      <StateBox kind="empty" title={tr('‘{title}’ 문서가 아직 없습니다', { title: wantedTitle })}>
        <span>{tr('[[{title}]] 링크가 가리키는 문서입니다. 지금 만들 수 있습니다.', { title: wantedTitle })}</span>
        <button class="btn primary" onclick={() => createPage(null, wantedTitle)} disabled={creating}>
          <Icon name="plus" size={14} />{tr('‘{title}’ 만들기', { title: wantedTitle })}
        </button>
      </StateBox>
    {:else if pages}
      <StateBox kind="empty" title={tr('문서를 고르세요')}>
        <span>{tr('왼쪽 목록에서 문서를 열거나 새 문서를 만드세요. 본문은 쓰는 대로 서식이 적용되고 자동으로 저장됩니다 (저장 형식은 마크다운).')}</span>
        <button class="btn" onclick={() => createPage(null)} disabled={creating}><Icon name="plus" size={14} />{tr('새 문서')}</button>
      </StateBox>
    {/if}
  </section>
  {#if current && propsOpen}
    {@const doc = current}
    {#snippet place()}{@render placeFields(doc)}{@render periodField(doc)}{/snippet}
    {#key current.id}
  <PropertiesPanel
    docked={wide.current}
    brief={!phone.current}
    place={phone.current ? place : undefined}
    itemId={current.id}
    onclose={() => (propsOver = false)}
    onchange={(item) => {
      // The panel changes other fields; its history can bring back another title and body.
      if (item.id === editId && !inFlight && facing(item) === 'adopt') adopt(item);
      else replacePage(item);
    }}
    ondeleted={(id) => {
      // Sub-pages go to the trash with their parent.
      if (pages) {
        const gone = subtreeIds(pages, id);
        pages = pages.filter((p) => !gone.has(p.id));
      }
      if (id === editId) editId = null;
      navigate('/pages', { replace: true });
    }}
  />
    {/key}
  {/if}
</div>


{#if showTrash}
  <TrashDialog
    onclose={() => (showTrash = false)}
    onrestored={(item) => {
      // Sub-documents come back with it, and only the list knows them.
      void load().then(() => navigate(`/pages/${encodeURIComponent(item.id)}`));
    }}
  />
{/if}

{#if showHistory && current}
  <RevisionsDialog
    itemId={current.id}
    onclose={() => (showHistory = false)}
    onrestored={(item) => {
      adopt(item);
      conflict = null;
      recovered = null;
      clearStash(item.id);
      saveState = 'saved';
      toast(tr('이전 상태로 복원했습니다.'));
    }}
  />
{/if}

<style>
  .pages {
    display: grid;
    grid-template-columns: 300px minmax(0, 1fr) auto;
    height: 100%;
    min-height: 0;
  }
  .tree {
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-right: 1px solid var(--border);
    background: var(--surface);
  }
  .tree-head {
    display: flex;
    align-items: center;
    gap: 6px;
    min-height: 48px;
    padding: 0 10px 0 14px;
    border-bottom: 1px solid var(--border);
  }
  .tree-empty {
    display: grid;
    justify-items: start;
    gap: 8px;
    padding: 16px 14px;
    font-size: 13px;
  }
  .tree :global(.state) {
    margin: 12px;
  }
  .nodes {
    flex: 1;
    min-height: 60px;
    margin: 0;
    padding: 6px;
    list-style: none;
    overflow: auto;
  }
  .nodes.droproot {
    background: var(--accent-soft);
  }
  .node {
    display: flex;
    align-items: center;
    gap: 2px;
    min-height: 28px;
    padding-right: 4px;
    border-radius: var(--radius-sm);
  }
  .node:hover {
    background: var(--surface-2);
  }
  .node.active {
    background: var(--accent-soft);
  }
  .node.drop {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .node.drop-before {
    box-shadow: inset 0 2px 0 var(--accent);
  }
  .node.drop-after {
    box-shadow: inset 0 -2px 0 var(--accent);
  }
  .node a {
    flex: 1;
    min-width: 0;
    padding: 4px 2px;
    overflow: hidden;
    color: var(--text);
    font-size: 13.5px;
    text-decoration: none;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* The number sits in a column of its own, so the titles of one level start at one place. */
  .node a {
    display: flex;
    align-items: baseline;
  }
  .tree-code {
    flex: none;
    width: 9.5ch;
    margin-right: 6px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tree-title {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .node.active a {
    color: var(--accent-soft-text);
    font-weight: 700;
  }
  .twisty {
    flex: none;
    display: grid;
    place-items: center;
    width: 18px;
    height: 22px;
    padding: 0;
    border: 0;
    border-radius: 3px;
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }
  .twisty:hover:not(.none) {
    background: var(--surface-3);
    color: var(--text);
  }
  .twisty.none {
    cursor: default;
  }
  .node-tools {
    display: none;
    gap: 1px;
  }
  .node:hover .node-tools,
  .node:focus-within .node-tools {
    display: inline-flex;
  }
  .node-tools button {
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    padding: 0;
    border: 0;
    border-radius: 3px;
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }
  .node-tools button:hover {
    background: var(--surface-3);
    color: var(--text);
  }
  .rename {
    flex: 1;
    min-width: 0;
    height: 24px;
    padding: 0 4px;
    border: 1px solid var(--accent);
    border-radius: 3px;
    background: var(--surface);
    font-size: 13.5px;
  }
  .trash-open {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 8px 14px;
    border: 0;
    border-top: 1px solid var(--border);
    background: transparent;
    color: var(--text-2);
    font-size: 12.5px;
    text-align: left;
    cursor: pointer;
  }
  .trash-open:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .tree-hint {
    padding: 8px 14px 10px;
    border-top: 1px solid var(--border);
    font-size: 11.5px;
  }
  .doc {
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .doc-head {
    padding: 10px 18px 8px;
    border-bottom: 1px solid var(--border);
    background: var(--surface);
  }
  .title {
    width: 100%;
    padding: 2px 0;
    border: 0;
    outline: 0;
    background: transparent;
    font-size: 21px;
    font-weight: 800;
    letter-spacing: -0.02em;
  }
  .title-box {
    position: relative;
  }
  .title-box.drawn input {
    color: transparent;
  }
  .title-drawn {
    position: absolute;
    inset: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    pointer-events: none;
  }
  .title::placeholder {
    color: var(--text-3);
  }
  .doc-meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px 10px;
    margin-top: 4px;
  }
  .docno,
  .period {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .docno .input {
    width: 96px;
    height: 28px;
    font-family: var(--font-mono);
    font-size: 12.5px;
  }
  .period .input {
    width: 132px;
    height: 28px;
    font-size: 12.5px;
  }
  .docno-fixed {
    font-size: 12.5px;
  }
  .parent {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .parent .select {
    width: auto;
    max-width: 200px;
    min-height: 26px;
    padding: 2px 6px;
  }
  .tags {
    min-width: 180px;
    max-width: 380px;
  }
  .save {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 12px;
    color: var(--text-3);
    font-variant-numeric: tabular-nums;
  }
  .save.saved {
    color: var(--ok);
  }
  .save.dirty,
  .save.saving {
    color: var(--warn);
  }
  .save.error,
  .save.conflict {
    color: var(--fail);
    font-weight: 600;
  }
  .conflict {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    margin-top: 8px;
    padding: 6px 10px;
    border: 1px solid var(--fail);
    border-radius: var(--radius-sm);
    background: var(--fail-soft);
    font-size: 12.5px;
  }
  .conflict.recovered {
    border-color: var(--warn);
    background: var(--warn-soft);
  }
  .doc-editor {
    flex: 1;
    min-height: 0;
  }
  .doc :global(.state) {
    margin: 32px 24px;
  }
  .btn.on {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
  .back {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 2px 8px 4px 0;
    color: var(--text-2);
    font-size: 13px;
    text-decoration: none;
  }
  @media (max-width: 1200px) {
    .pages {
      grid-template-columns: 240px minmax(0, 1fr);
    }
  }
  /* A phone shows the list or the document, never both. */
  @media (max-width: 760px) {
    .pages {
      grid-template-columns: minmax(0, 1fr);
    }
    .pages.reading .tree,
    .pages:not(.reading) .doc {
      display: none;
    }
    .doc-head {
      padding: 8px 12px 6px;
    }
    /* Tags and history are in the properties there; nothing can be dragged. */
    .tree-hint,
    .doc-meta .tags,
    .doc-meta .history {
      display: none;
    }
    .node {
      min-height: 38px;
    }
  }
</style>
