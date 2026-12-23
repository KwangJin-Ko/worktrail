import { describe, expect, it } from 'vitest';
import { Schema, type Node as ProseNode } from '@milkdown/kit/prose/model';
import { caretAfterReplace, holdsTexts, leaveSaveBase, pendingText, repeatOnConflict, retryDelay, sameTitle, saveMayRetry, stampFollows, takeOver, textsMatch, type Texts, type Version } from './doc-sync';

// One document in three states: as the drafts know it, with another field changed elsewhere, and
// with its second paragraph rewritten elsewhere (Claude's doc_edit).
const base: Texts = { title: '여행 계획', body: '첫 문단.\n\n둘째 문단.\n' };
const version = (updated_at: string, over: Partial<Version> = {}): Version => ({ title: base.title, body_md: base.body, updated_at, ...over });
const T1 = '2026-12-12T09:00:00.000Z';
const T2 = '2026-12-12T09:00:05.000Z';
const T3 = '2026-12-12T09:00:09.000Z';
const elsewhere = '첫 문단.\n\n둘째 문단을 Claude 가 고침.\n';
// The same syllable composed (NFC, as the server stores it) and as separate jamo (NFD).
const NFC = '한';
const NFD = '한';

describe('titles', () => {
  it('are the same with and without spaces at the edges, as the server stores them trimmed', () => {
    expect(sameTitle('여행 계획 ', '여행 계획')).toBe(true);
    expect(sameTitle(' 여행 계획', '여행 계획')).toBe(true);
    expect(sameTitle('여행  계획', '여행 계획')).toBe(false);
    expect(sameTitle('여행 계획 초안', '여행 계획')).toBe(false);
  });
  it('are compared in NFC', () => {
    expect(NFC).not.toBe(NFD);
    expect(sameTitle(NFD, NFC)).toBe(true);
  });
});

describe('textsMatch', () => {
  it('holds for the version the drafts started from, whatever else changed in it', () => {
    expect(textsMatch(version(T1), base)).toBe(true);
    expect(textsMatch(version(T2), base)).toBe(true);
    expect(textsMatch(version(T2), { ...base, title: '여행 계획 ' })).toBe(true);
    expect(textsMatch(version(T2, { body_md: NFC }), { ...base, body: NFD })).toBe(true);
  });
  it('fails when the title or the body is another one', () => {
    expect(textsMatch(version(T2, { body_md: elsewhere }), base)).toBe(false);
    expect(textsMatch(version(T2, { title: 'Claude 가 붙인 제목' }), base)).toBe(false);
    // a blank line at the end of a body is part of it
    expect(textsMatch(version(T2, { body_md: `${base.body}\n` }), base)).toBe(false);
  });
});

describe('pendingText', () => {
  it('is null when the drafts are what the server has', () => {
    expect(pendingText({ ...base }, base, true)).toBeNull();
    expect(pendingText({ title: base.title, body: NFD }, { title: base.title, body: NFC }, true)).toBeNull();
  });
  it('does not count a space typed at the end of the title', () => {
    expect(pendingText({ title: '여행 계획 ', body: base.body }, base, true)).toBeNull();
    // also when the title was saved with that space and the base still has it
    expect(pendingText({ title: '여행 계획', body: base.body }, { title: '여행 계획 ', body: base.body }, true)).toBeNull();
  });
  it('holds only the texts that differ, in NFC', () => {
    expect(pendingText({ title: '여행 계획 초안', body: base.body }, base, true)).toEqual({ title: '여행 계획 초안' });
    expect(pendingText({ title: base.title, body: `${base.body}${NFD}` }, base, true)).toEqual({ body_md: `${base.body}${NFC}` });
    expect(pendingText({ title: `여행 ${NFD}`, body: base.body }, base, true)).toEqual({ title: `여행 ${NFC}` });
    expect(pendingText({ title: '새 제목', body: '새 본문' }, base, true)).toEqual({ title: '새 제목', body_md: '새 본문' });
  });
  it('never sends a body that was not loaded yet', () => {
    expect(pendingText({ title: base.title, body: '' }, base, false)).toBeNull();
    expect(pendingText({ title: '새 제목', body: '' }, base, false)).toEqual({ title: '새 제목' });
  });
});

describe('repeatOnConflict: a refused save may go on top of the server version only when its texts are untouched there', () => {
  it('repeats when another field was changed (the texts are the ones the drafts started from)', () => {
    expect(repeatOnConflict({ body_md: '내가 쓴 본문' }, version(T2), base)).toBe(true);
    expect(repeatOnConflict({ title: '새 제목' }, version(T2), base)).toBe(true);
    expect(repeatOnConflict({ title: '새 제목', body_md: '내가 쓴 본문' }, version(T2), base)).toBe(true);
  });
  it('does not repeat a body save over a body that was changed elsewhere', () => {
    expect(repeatOnConflict({ body_md: '내가 쓴 본문' }, version(T2, { body_md: elsewhere }), base)).toBe(false);
    expect(repeatOnConflict({ title: '새 제목', body_md: '내가 쓴 본문' }, version(T2, { body_md: elsewhere }), base)).toBe(false);
  });
  it('does not repeat a title save over a title that was changed elsewhere', () => {
    expect(repeatOnConflict({ title: '새 제목' }, version(T2, { title: 'Claude 가 붙인 제목' }), base)).toBe(false);
    expect(repeatOnConflict({ title: '새 제목', body_md: '내가 쓴 본문' }, version(T2, { title: 'Claude 가 붙인 제목' }), base)).toBe(false);
  });
  it('looks only at the texts being saved: the other one may have changed', () => {
    expect(repeatOnConflict({ title: '새 제목' }, version(T2, { body_md: elsewhere }), base)).toBe(true);
    expect(repeatOnConflict({ body_md: '내가 쓴 본문' }, version(T2, { title: 'Claude 가 붙인 제목' }), base)).toBe(true);
  });
  it('takes a title that was saved with a space at its end for the trimmed one of the server', () => {
    expect(repeatOnConflict({ title: '여행 계획 초안' }, version(T2), { ...base, title: '여행 계획 ' })).toBe(true);
  });
  it('compares in NFC', () => {
    expect(repeatOnConflict({ body_md: '내가 쓴 본문' }, version(T2, { body_md: NFC }), { ...base, body: NFD })).toBe(true);
  });
  it('does not repeat without the version of the server', () => {
    expect(repeatOnConflict({ body_md: '내가 쓴 본문' }, undefined, base)).toBe(false);
    expect(repeatOnConflict({ body_md: '내가 쓴 본문' }, null, base)).toBe(false);
  });
});

describe('takeOver: a version of the open document that came from the server', () => {
  const clean = { draft: { ...base }, base, bodyReady: true, stamp: T1 };
  it('adopts a newer version with other texts while nothing is unsaved', () => {
    expect(takeOver({ ...clean, item: version(T2, { body_md: elsewhere }) })).toBe('adopt');
    expect(takeOver({ ...clean, item: version(T2, { title: 'Claude 가 붙인 제목' }) })).toBe('adopt');
  });
  it('keeps an unsaved draft: it meets the change at its save', () => {
    const typing = { ...clean, draft: { title: base.title, body: `${base.body}쓰는 중` } };
    expect(takeOver({ ...typing, item: version(T2, { body_md: elsewhere }) })).toBe('keep');
    const retitling = { ...clean, draft: { title: '여행 계획 초안', body: base.body } };
    expect(takeOver({ ...retitling, item: version(T2, { body_md: elsewhere }) })).toBe('keep');
    // also when only another field changed: the save is repeated on top of it
    expect(takeOver({ ...typing, item: version(T2) })).toBe('keep');
  });
  it('only moves the stamp when the texts are the same on a newer version', () => {
    expect(takeOver({ ...clean, item: version(T2) })).toBe('restamp');
  });
  it('has nothing to do with a version that is not newer than the stamp', () => {
    expect(takeOver({ ...clean, item: version(T1) })).toBe('keep');
    expect(takeOver({ ...clean, stamp: T3, item: version(T2, { body_md: elsewhere }) })).toBe('keep');
  });
  it('does not take a space typed at the end of the title for a change, on either side', () => {
    // typed and not saved: the draft is clean, Claude's edit is taken over
    expect(takeOver({ ...clean, draft: { title: '여행 계획 ', body: base.body }, item: version(T2, { body_md: elsewhere }) })).toBe('adopt');
    // saved with the space (the base has it): the server's trimmed title is the same title
    const spaced = { ...clean, draft: { title: '여행 계획 ', body: base.body }, base: { ...base, title: '여행 계획 ' } };
    expect(takeOver({ ...spaced, item: version(T2) })).toBe('restamp');
  });
  it('waits for a body that is still being loaded', () => {
    expect(takeOver({ ...clean, bodyReady: false, draft: { title: base.title, body: '' }, base: { title: base.title, body: '' }, item: version(T2, { body_md: elsewhere }) })).toBe('keep');
  });
  it('decides by the texts when there is no stamp yet', () => {
    expect(takeOver({ ...clean, stamp: null, item: version(T2) })).toBe('restamp');
    expect(takeOver({ ...clean, stamp: null, item: version(T2, { body_md: elsewhere }) })).toBe('adopt');
  });
  it('does not replace the texts under a word that is still being composed', () => {
    // its letters may be saved already: the drafts are clean, the input method still holds them
    expect(takeOver({ ...clean, composing: true, item: version(T2, { body_md: elsewhere }) })).toBe('keep');
    expect(takeOver({ ...clean, composing: true, item: version(T2, { title: 'Claude 가 붙인 제목' }) })).toBe('keep');
    // moving the stamp changes nothing on screen
    expect(takeOver({ ...clean, composing: true, item: version(T2) })).toBe('restamp');
    expect(takeOver({ ...clean, composing: false, item: version(T2, { body_md: elsewhere }) })).toBe('adopt');
  });
});

describe('stampFollows: the stamp moves to the answer of a save only when the bases describe that version', () => {
  it('follows an ordinary save', () => {
    const body = '내가 쓴 본문';
    expect(stampFollows({ body_md: body }, version(T2, { body_md: body }), { title: base.title, body })).toBe(true);
    expect(stampFollows({ title: '새 제목' }, version(T2, { title: '새 제목' }), { title: '새 제목', body: base.body })).toBe(true);
    expect(stampFollows({ title: '새 제목', body_md: body }, version(T2, { title: '새 제목', body_md: body }), { title: '새 제목', body })).toBe(true);
  });
  it('follows a title save whose title ends with a space (the server answers with the trimmed one)', () => {
    expect(stampFollows({ title: '여행 계획 ' }, version(T2), { title: '여행 계획 ', body: base.body })).toBe(true);
    expect(stampFollows({ body_md: '내가 쓴 본문' }, version(T2, { body_md: '내가 쓴 본문' }), { title: '여행 계획 ', body: '내가 쓴 본문' })).toBe(true);
  });
  it('stays behind when a title save was repeated over a body changed elsewhere and the body draft is being typed', () => {
    // the body base is still the text from before Claude's edit: the draft did not follow
    expect(stampFollows({ title: '새 제목' }, version(T2, { title: '새 제목', body_md: elsewhere }), { title: '새 제목', body: base.body })).toBe(false);
  });
  it('follows once the draft that was not being typed has taken the answer over', () => {
    expect(stampFollows({ title: '새 제목' }, version(T2, { title: '새 제목', body_md: elsewhere }), { title: '새 제목', body: elsewhere })).toBe(true);
  });
  it('stays behind when a body save was repeated over a title changed elsewhere and the title is being typed', () => {
    const body = '내가 쓴 본문';
    expect(stampFollows({ body_md: body }, version(T2, { title: 'Claude 가 붙인 제목', body_md: body }), { title: base.title, body })).toBe(false);
    expect(stampFollows({ body_md: body }, version(T2, { title: 'Claude 가 붙인 제목', body_md: body }), { title: 'Claude 가 붙인 제목', body })).toBe(true);
  });
  it('leaves the stamp to the load while the body is not loaded (its base is empty)', () => {
    expect(stampFollows({ title: '새 제목' }, version(T2, { title: '새 제목' }), { title: '새 제목', body: '' })).toBe(false);
  });
});

describe('leaveSaveBase: what the save of a document that was left goes on top of', () => {
  const left = { patch: { body_md: '첫 문단. AAA BBB\n\n둘째 문단.\n' }, stamp: T1, base, listed: T3 };
  it('is the stamp and the base of the moment it was left when no save was on its way', () => {
    expect(leaveSaveBase(left)).toEqual({ stamp: T1, base });
    expect(leaveSaveBase({ ...left, flight: null })).toEqual({ stamp: T1, base });
  });
  it('is the answer of a save of the same document that went through', () => {
    const saved = version(T2, { body_md: '첫 문단. AAA\n\n둘째 문단.\n' });
    const on = leaveSaveBase({ ...left, flight: { patch: { body_md: saved.body_md }, on: T1, saved } });
    expect(on).toEqual({ stamp: T2, base: { title: saved.title, body: saved.body_md } });
  });
  it('is never the version of the list after a save that failed', () => {
    // the list was loaded again meanwhile and knows Claude's version (T3): the old stamp is refused
    expect(leaveSaveBase({ ...left, flight: { patch: left.patch, on: T1, saved: null } })).toEqual({ stamp: T1, base });
    // nothing but a title, typed before the body was loaded: the version the failed save was sent on
    const early = { patch: { title: '새 제목' }, stamp: null, base: { title: base.title, body: '' }, listed: T3 };
    expect(leaveSaveBase({ ...early, flight: { patch: early.patch, on: T1, saved: null } }).stamp).toBe(T1);
  });
  it('is the stamp of the moment it was left after a save that failed, also when that save went on an older one', () => {
    // a tag set meanwhile moved the stamp (T2) past the version the failed save was sent on (T1)
    expect(leaveSaveBase({ ...left, stamp: T2, flight: { patch: left.patch, on: T1, saved: null } })).toEqual({ stamp: T2, base });
  });
  it('stands on the version of the list only when there is no other', () => {
    expect(leaveSaveBase({ patch: { title: '새 제목' }, stamp: null, base: { title: base.title, body: '' }, listed: T3 })).toEqual({ stamp: T3, base: { title: base.title, body: '' } });
  });
  it('does not take the answer of a title save for the version of a body that was changed elsewhere', () => {
    // the title save was repeated over Claude's edit; the body typed meanwhile is based on the text before it
    const saved = version(T2, { title: '새 제목', body_md: elsewhere });
    const on = leaveSaveBase({ ...left, patch: { title: '새 제목', body_md: '첫 문단. 내가 씀\n\n둘째 문단.\n' }, flight: { patch: { title: '새 제목' }, on: T1, saved } });
    expect(on).toEqual({ stamp: T1, base });
    // and the server's answer to that old stamp is not repeated either
    expect(repeatOnConflict({ title: '새 제목', body_md: '첫 문단. 내가 씀\n\n둘째 문단.\n' }, saved, on.base)).toBe(false);
  });
  it('does not take the answer of a body save for the version of a title that was changed elsewhere', () => {
    // the body save was repeated over Claude's new title; the title typed meanwhile is based on the old one
    const saved = version(T2, { title: 'Claude 가 붙인 제목', body_md: '첫 문단. AAA\n\n둘째 문단.\n' });
    const on = leaveSaveBase({ ...left, patch: { title: '여행 계획 초안', body_md: left.patch.body_md }, flight: { patch: { body_md: saved.body_md }, on: T1, saved } });
    expect(on).toEqual({ stamp: T1, base });
  });
  it('takes the answer when the text changed elsewhere is not one being saved', () => {
    const saved = version(T2, { title: 'Claude 가 붙인 제목', body_md: '첫 문단. AAA\n\n둘째 문단.\n' });
    const on = leaveSaveBase({ ...left, flight: { patch: { body_md: saved.body_md }, on: T1, saved } });
    expect(on.stamp).toBe(T2);
  });
});

describe('holdsTexts: the save of a document that was left has nothing to send when the save on its way stored it all', () => {
  const saved = version(T2, { title: '여행 계획', body_md: '첫 문단. AAA\n\n둘째 문단.\n' });
  it('holds when every text sent is there, a title as the server stores it', () => {
    expect(holdsTexts(saved, { body_md: saved.body_md })).toBe(true);
    expect(holdsTexts(saved, { title: '여행 계획 ', body_md: saved.body_md })).toBe(true);
    expect(holdsTexts(version(T2, { body_md: NFC }), { body_md: NFD })).toBe(true);
  });
  it('does not hold when more was typed after that save was sent', () => {
    expect(holdsTexts(saved, { body_md: '첫 문단. AAA BBB\n\n둘째 문단.\n' })).toBe(false);
    expect(holdsTexts(saved, { title: '여행 계획 초안' })).toBe(false);
    expect(holdsTexts(saved, { title: '여행 계획 초안', body_md: saved.body_md })).toBe(false);
    expect(holdsTexts(saved, { title: '여행 계획', body_md: '첫 문단. AAA BBB\n\n둘째 문단.\n' })).toBe(false);
  });
});

describe('caretAfterReplace: the caret stays at its text when the document is replaced', () => {
  const schema = new Schema({ nodes: { doc: { content: 'block+' }, paragraph: { group: 'block', content: 'text*' }, text: {} } });
  const doc = (...paragraphs: string[]): ProseNode =>
    schema.node('doc', null, paragraphs.map((text) => schema.node('paragraph', null, text ? [schema.text(text)] : [])));
  /** The position behind the `offset`-th character of paragraph `index`. */
  const at = (node: ProseNode, index: number, offset: number): number => {
    let pos = 1;
    for (let i = 0; i < index; i++) pos += node.child(i).nodeSize;
    return pos + offset;
  };
  const before = doc('하나 문단', '둘 문단', '셋 문단');

  it('moves by what was added in front of it', () => {
    const after = doc('하나 문단 (Claude 가 고침)', '둘 문단', '셋 문단');
    expect(caretAfterReplace(before.content, after.content, at(before, 2, 4))).toBe(at(after, 2, 4));
    expect(caretAfterReplace(before.content, after.content, at(before, 1, 1))).toBe(at(after, 1, 1));
  });
  it('moves back by what was removed in front of it', () => {
    const after = doc('하나', '둘 문단', '셋 문단');
    expect(caretAfterReplace(before.content, after.content, at(before, 2, 2))).toBe(at(after, 2, 2));
  });
  it('follows a paragraph put in or taken out above it', () => {
    const more = doc('하나 문단', '새 문단', '둘 문단', '셋 문단');
    expect(caretAfterReplace(before.content, more.content, at(before, 2, 4))).toBe(at(more, 3, 4));
    const fewer = doc('하나 문단', '셋 문단');
    expect(caretAfterReplace(before.content, fewer.content, at(before, 2, 4))).toBe(at(fewer, 1, 4));
  });
  it('stays where it is in front of the change', () => {
    const after = doc('하나 문단', '둘 문단', '셋 문단을 고침');
    expect(caretAfterReplace(before.content, after.content, at(before, 0, 2))).toBe(at(after, 0, 2));
    expect(caretAfterReplace(before.content, after.content, at(before, 2, 4))).toBe(at(after, 2, 4));
  });
  it('goes to the start of the change when it was inside the changed text', () => {
    const after = doc('하나 문단', '다른 글', '셋 문단');
    expect(caretAfterReplace(before.content, after.content, at(before, 1, 2))).toBe(at(after, 1, 0));
  });
  it('stays in the document when the same text is repeated or removed', () => {
    const one = doc('가나');
    const two = doc('가나가나');
    expect(caretAfterReplace(one.content, two.content, at(one, 0, 2))).toBe(at(one, 0, 2));
    expect(caretAfterReplace(two.content, one.content, at(two, 0, 4))).toBe(at(one, 0, 2));
    expect(caretAfterReplace(two.content, doc('').content, at(two, 0, 4))).toBe(1);
    // inside the repeat that was removed: the start of the change, not in front of it
    expect(caretAfterReplace(two.content, one.content, at(two, 0, 3))).toBe(at(one, 0, 2));
  });
  it('does not move in an unchanged document', () => {
    expect(caretAfterReplace(before.content, doc('하나 문단', '둘 문단', '셋 문단').content, at(before, 1, 3))).toBe(at(before, 1, 3));
  });
});

describe('a save that failed', () => {
  it('is sent again only when the server did not refuse it', () => {
    expect([0, 408, 429, 500, 502, 503].every(saveMayRetry)).toBe(true);
    expect([400, 401, 403, 404, 409, 413].some(saveMayRetry)).toBe(false);
  });
  it('waits longer each time, but never long', () => {
    expect([0, 1, 2, 3, 4, 50].map(retryDelay)).toEqual([2000, 4000, 8000, 16000, 20000, 20000]);
  });
});
