// How the documents view (views/Pages.svelte) deals with versions of the open document.
//
// The view holds a title and a body as drafts, the texts the server had when the drafts started
// (the base) and the version those texts are from (the stamp: the item's updated_at). The same
// document can be changed elsewhere at any time: by Claude through the server's tools, in another
// tab, by a rename that rewrites the links in it. Two things have to hold: nothing typed here is
// dropped without a notice, and nothing changed elsewhere is written over without one. The
// decisions that keep both are here, apart from the view, so that they can be tested.

/** A title and a body: the drafts of the open document, or the texts they started from. */
export interface Texts {
  title: string;
  body: string;
}

/** The texts a save sends: only those that differ from what the server has. */
export interface TextPatch {
  title?: string;
  body_md?: string;
}

/** What is read of a version of the document as the server answered it (every Item has these). */
export interface Version {
  title: string;
  body_md: string;
  updated_at: string;
}

const norm = (s: string): string => s.normalize('NFC');

/**
 * Titles are compared the way the server stores them: in NFC and without the spaces at their
 * edges. A space typed at the end of a title (the next word is still to come) is not a change,
 * and a title that was saved with one is the title the server answers with.
 */
export function sameTitle(a: string, b: string): boolean {
  return norm(a).trim() === norm(b).trim();
}
const sameBody = (a: string, b: string): boolean => norm(a) === norm(b);

/** Whether a version of the server has the texts the drafts started from. */
export function textsMatch(item: Pick<Version, 'title' | 'body_md'>, base: Texts): boolean {
  return sameTitle(item.title, base.title) && sameBody(item.body_md, base.body);
}

/**
 * The texts of the drafts that differ from what the server has, or null when nothing is unsaved.
 * A body that was not loaded yet (`bodyReady` false) is never sent: its draft is still empty.
 */
export function pendingText(draft: Texts, base: Texts, bodyReady: boolean): TextPatch | null {
  const patch: TextPatch = {};
  if (!sameTitle(draft.title, base.title)) patch.title = norm(draft.title);
  if (bodyReady && !sameBody(draft.body, base.body)) patch.body_md = norm(draft.body);
  return patch.title === undefined && patch.body_md === undefined ? null : patch;
}

/**
 * A save was refused because the server has a newer version (409, with that version). It may be
 * sent again on top of that version only when the texts being saved are still there as the drafts
 * knew them: something else was changed (a tag, the state, the place in the tree, the other
 * text). A text that was changed elsewhere is never written over by a repeat: that is a conflict,
 * and the owner decides.
 */
export function repeatOnConflict(patch: TextPatch, current: Pick<Version, 'title' | 'body_md'> | null | undefined, base: Texts): boolean {
  if (!current) return false;
  return (
    (patch.title === undefined || sameTitle(current.title, base.title)) &&
    (patch.body_md === undefined || sameBody(current.body_md, base.body))
  );
}

/**
 * What to do with a version of the open document that came from the server:
 *   keep     nothing. An unsaved edit meets the change at its save (and ends as a conflict there),
 *            a version that is not newer than the stamp has no news, and a body that is still
 *            being loaded arrives with that load.
 *   restamp  the texts are the same on a newer version (another field was changed): saves go on
 *            top of that one from now on.
 *   adopt    the texts were changed elsewhere and nothing here is unsaved: the drafts start over
 *            from them.
 *
 * `composing`: a word is being composed in the title or the body (Hangul, kana: the input method
 * still holds its last letters and puts the finished ones in their place). Its letters are in the
 * drafts already, and may even be saved, but the texts are not taken over meanwhile: replaced
 * under the input method, what it puts in next would land beside a copy of what it held. A later
 * look at the server takes the version over, or the word, once finished, meets it at its save.
 */
export type TakeOver = 'keep' | 'restamp' | 'adopt';
export function takeOver(o: { draft: Texts; base: Texts; bodyReady: boolean; stamp: string | null; item: Version; composing?: boolean }): TakeOver {
  if (!o.bodyReady || pendingText(o.draft, o.base, true) !== null) return 'keep';
  if (o.stamp !== null && Date.parse(o.item.updated_at) <= Date.parse(o.stamp)) return 'keep';
  if (textsMatch(o.item, o.base)) return 'restamp';
  return o.composing ? 'keep' : 'adopt';
}

/**
 * After a save: may the stamp move to the version the server answered with? Only when the texts
 * of that version are the ones the bases describe (`base`: as they are after the save, a draft
 * that was not being typed has followed the answer). A text that was part of the save is on the
 * server as sent. One that was not may have been changed elsewhere while its draft was being
 * typed: the save was repeated on top of that change (see repeatOnConflict). Then the stamp stays
 * behind, the next save of that draft is refused and ends as a conflict instead of writing over
 * the change.
 */
export function stampFollows(patch: TextPatch, answer: Pick<Version, 'title' | 'body_md'>, base: Texts): boolean {
  return (
    (patch.title !== undefined || sameTitle(answer.title, base.title)) &&
    (patch.body_md !== undefined || sameBody(answer.body_md, base.body))
  );
}

/** A save that was on its way when its document was left. */
export interface Flight {
  /** What it sent. */
  patch: TextPatch;
  /** The version it was sent on top of. */
  on: string;
  /** The server's answer; null when the save failed. */
  saved: Version | null;
}

/**
 * The version, and its texts, that the save of a document that was left goes on top of. `stamp`
 * and `base` are the ones of the moment the document was left, `listed` is the version the list
 * has for it.
 *
 * A save of the same document that was on its way (`flight`) and went through has moved the
 * version to its answer. What it sent is on the server; a text it did not send has to be there as
 * its draft knew it, or it was changed elsewhere and must not be written over: then, and after a
 * save that failed, the save goes on top of the old version and the server refuses it if that one
 * is behind. The version of the list is never taken for a version of the texts: the list follows
 * every change, also the ones made elsewhere. It only stands in when there is no other (only a
 * title was typed, before the body was loaded, and nothing was sent yet).
 */
export function leaveSaveBase(o: {
  patch: TextPatch;
  flight?: Flight | null;
  stamp: string | null;
  base: Texts;
  listed: string;
}): { stamp: string; base: Texts } {
  const f = o.flight ?? null;
  if (f?.saved) {
    const title = o.patch.title === undefined || f.patch.title !== undefined || sameTitle(f.saved.title, o.base.title);
    const body = o.patch.body_md === undefined || f.patch.body_md !== undefined || sameBody(f.saved.body_md, o.base.body);
    if (title && body) return { stamp: f.saved.updated_at, base: { title: f.saved.title, body: f.saved.body_md } };
  }
  return { stamp: o.stamp ?? f?.on ?? o.listed, base: o.base };
}

/**
 * Whether a version of the server has every text of a save as it was sent (a title as the server
 * stores it). The save of a document that was left has nothing to send when the save that was on
 * its way stored all of it: sent again on that version, it could only be refused by a change made
 * elsewhere since, and report a text as not saved that is on the server.
 */
export function holdsTexts(version: Pick<Version, 'title' | 'body_md'>, patch: TextPatch): boolean {
  return (patch.title === undefined || sameTitle(version.title, patch.title)) && (patch.body_md === undefined || sameBody(version.body_md, patch.body_md));
}

/**
 * Whether a save that failed with this HTTP status may be sent again unasked: the server was not
 * reached (0), or had trouble of its own. A refusal (400, 401, 409, 413) stays one until the
 * owner does something.
 */
export function saveMayRetry(status: number): boolean {
  return status === 0 || status === 408 || status === 429 || status >= 500;
}
/** Pause before the next try: 2, 4, 8, 16 seconds, then every 20. */
export function retryDelay(failures: number): number {
  return Math.min(20_000, 2_000 * 2 ** Math.min(failures, 4));
}

/** The part of a ProseMirror fragment that caretAfterReplace reads. */
interface Diffable<T> {
  readonly size: number;
  findDiffStart(other: T): number | null;
  findDiffEnd(other: T): { a: number; b: number } | null;
}

/**
 * Where the caret belongs after the document under it was replaced by another version (`before`
 * and `after` are the contents of the two documents, `head` is the old position): at the same
 * text. In front of the changed range it stays where it is, behind it it moves by what was added
 * or removed, inside it it goes to the start of the change.
 */
export function caretAfterReplace<T extends Diffable<T>>(before: T, after: T, head: number): number {
  let pos = head;
  const start = before.findDiffStart(after);
  const end = start === null ? null : before.findDiffEnd(after);
  if (start !== null && end && head > start) {
    let { a, b } = end;
    // A repeated text ("가" put behind "가") is the same from both ends: the end of the change
    // must not come to lie in front of its start.
    const overlap = start - Math.min(a, b);
    if (overlap > 0) {
      a += overlap;
      b += overlap;
    }
    pos = head >= a ? head + (b - a) : start;
  }
  return Math.max(0, Math.min(pos, after.size));
}
