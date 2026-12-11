// The two pop-up lists of the editor: "/" offers the block formats, "[[" offers documents and their
// headings. One ProseMirror plugin; the list is plain DOM under <body>.
import { isKorean, tr } from '../i18n';
import type { Node as ProseNode } from '@milkdown/kit/prose/model';
import { Plugin, PluginKey, type EditorState } from '@milkdown/kit/prose/state';
import type { EditorView } from '@milkdown/kit/prose/view';
import { findEmoji } from './emoji';

// One document, as opposed to the "문서" section ("Documents").
const ONE_DOC = isKorean ? '문서' : 'Document';

export interface SlashItem {
  id: string;
  label: string;
  /** What typing it by hand looks like. */
  hint: string;
  /** Extra words the filter matches (lower case). */
  words: string;
}
export const SLASH_ITEMS: SlashItem[] = [
  { id: 'h1', label: tr('제목 1'), hint: '#', words: 'h1 heading title 제목 큰' },
  { id: 'h2', label: tr('제목 2'), hint: '##', words: 'h2 heading 제목 중간' },
  { id: 'h3', label: tr('제목 3'), hint: '###', words: 'h3 heading 제목 작은' },
  { id: 'bullet', label: tr('글머리 목록'), hint: '-', words: 'ul list bullet 목록 리스트' },
  { id: 'ordered', label: tr('번호 목록'), hint: '1.', words: 'ol list number ordered 목록 번호 리스트' },
  { id: 'task', label: tr('할 일 (체크박스)'), hint: '[ ]', words: 'todo task check 할일 체크' },
  { id: 'quote', label: tr('인용'), hint: '>', words: 'quote blockquote 인용' },
  { id: 'quote-note', label: tr('인용: 노티'), hint: '[!NOTE]', words: 'note notice info 노티 알림 안내 참고 인용' },
  { id: 'quote-caution', label: tr('인용: 주의'), hint: '[!CAUTION]', words: 'caution 주의 조심 인용' },
  { id: 'quote-warning', label: tr('인용: 경고'), hint: '[!WARNING]', words: 'warning warn 경고 위험 인용' },
  { id: 'quote-slack', label: tr('슬랙 메시지 (붙여 넣을 칸)'), hint: '[!SLACK]', words: 'slack message chat 슬랙 메시지 메세지 채팅 대화' },
  { id: 'quote-mail', label: tr('메일 (붙여 넣을 칸)'), hint: '[!MAIL]', words: 'mail email message 메일 이메일 편지 메시지' },
  { id: 'code', label: tr('코드 블록'), hint: '```', words: 'code 코드' },
  { id: 'table', label: tr('표'), hint: '| |', words: 'table 표 테이블' },
  { id: 'hr', label: tr('구분선'), hint: '---', words: 'hr line divider 구분선 줄' },
  { id: 'file', label: tr('파일 올리기 (이미지·영상·문서)'), hint: tr('끌어 놓기'), words: 'file upload image video 파일 올리기 이미지 사진 영상 첨부 문서' },
  { id: 'icon', label: tr('내 아이콘 등록 (로고 등, :이름 으로 넣기)'), hint: tr('이미지'), words: 'icon logo emoji 아이콘 로고 등록 내' },
  { id: 'link', label: tr('문서 링크 (문서 또는 그 안의 제목 줄)'), hint: '[[', words: 'link wiki 링크 문서 연결 heading' },
];

export function filterSlash(query: string): SlashItem[] {
  const q = query.normalize('NFC').toLowerCase();
  if (!q) return SLASH_ITEMS;
  return SLASH_ITEMS.filter((i) => i.label.replace(/\s/g, '').toLowerCase().startsWith(q) || i.words.split(' ').some((w) => w.startsWith(q)));
}

export type Trigger = { mode: 'slash' | 'link' | 'emoji'; query: string; from: number; to: number };

/** The trigger the caret stands right after, if any. */
export function findTrigger(state: EditorState): Trigger | null {
  const { $from, empty } = state.selection;
  if (!empty || !$from.parent.isTextblock || $from.parent.type.spec.code) return null;
  const before = $from.parent.textBetween(0, $from.parentOffset, undefined, '￼');
  const link = /\[\[([^[\]\n￼]{0,80})$/.exec(before);
  if (link) return { mode: 'link', query: link[1], from: $from.pos - link[0].length, to: $from.pos };
  const slash = /(?:^|\s)\/([^\s/￼]{0,20})$/.exec(before);
  if (slash) return { mode: 'slash', query: slash[1], from: $from.pos - slash[1].length - 1, to: $from.pos };
  const emoji = /(?:^|\s):([^\s:\ufffc]{1,20})$/.exec(before);
  if (emoji) return { mode: 'emoji', query: emoji[1], from: $from.pos - emoji[1].length - 1, to: $from.pos };
  return null;
}

export interface LinkSource {
  /** Titles of the documents that can be linked. */
  titles(): Promise<string[]>;
  /** Headings of the document with that title. */
  headings(title: string): Promise<string[]>;
  /** Numbered records that can be linked (Claude Code sessions: CC-12), newest first. */
  records?(): Promise<{ code: string; title: string }[]>;
}

/** The owner's own icons: images stored under a name. */
export interface IconSource {
  list(): Promise<{ name: string; url: string }[]>;
}

interface Row {
  /** A small picture in front of the label (an icon of the owner's). */
  img?: string;
  label: string;
  hint: string;
  /** Enter. */
  pick: () => void;
  /** Tab, when there is something to go deeper into. */
  dive?: () => void;
}

export interface SuggestOptions {
  /** Apply a block format at the caret (the "/text" is gone already). */
  runSlash(id: string, view: EditorView): void;
  /** Put a wiki link in place of the range. */
  insertLink(view: EditorView, from: number, to: number, raw: string): void;
  linkSource?: LinkSource | null;
  icons?: IconSource | null;
  /** Put one of the owner's icons in place of the range. */
  insertIcon?(view: EditorView, from: number, to: number, icon: { name: string; url: string }): void;
}

const MAX_ROWS = 8;

export function createSuggest(options: SuggestOptions): { plugin: Plugin; onKey(view: EditorView, e: KeyboardEvent): boolean } {
  let box: HTMLDivElement | null = null;
  let rows: Row[] = [];
  let selected = 0;
  let active: Trigger | null = null;
  let dismissedFrom = -1;
  let titles: string[] | null = null;
  let titlesAsked = false;
  let records: { code: string; title: string }[] = [];
  const headingCache = new Map<string, string[]>();
  let ownIcons: { name: string; url: string }[] = [];
  void options.icons?.list().then((list) => (ownIcons = list), () => {});
  let viewRef: EditorView | null = null;

  const close = (): void => {
    active = null;
    rows = [];
    box?.remove();
    box = null;
  };
  const ownHeadings = (doc: ProseNode): string[] => {
    const out: string[] = [];
    doc.forEach((node) => {
      if (node.type.name === 'heading' && node.textContent.trim()) out.push(node.textContent.trim());
    });
    return out;
  };
  const match = (list: string[], q: string): string[] => {
    const k = q.normalize('NFC').toLowerCase().trim();
    const seen = new Set<string>();
    return list.filter((t) => t && !seen.has(t) && seen.add(t) && t.toLowerCase().includes(k));
  };
  const setText = (view: EditorView, t: Trigger, text: string): void => {
    view.dispatch(view.state.tr.insertText(text, t.from, t.to));
    view.focus();
  };

  function build(view: EditorView, t: Trigger): { rows: Row[]; note: string } {
    if (t.mode === 'slash') {
      return {
        note: '',
        rows: filterSlash(t.query).map((item) => ({
          label: item.label,
          hint: item.hint,
          pick: () => {
            close();
            if (item.id === 'link') return setText(view, t, '[[');
            view.dispatch(view.state.tr.delete(t.from, t.to));
            options.runSlash(item.id, view);
            view.focus();
          },
        })),
      };
    }
    if (t.mode === 'emoji') {
      // Asked for each time the list opens, so an icon registered a moment ago is there.
      if (options.icons && [...t.query].length === 1) {
        void options.icons.list().then(
          (list) => {
            const grew = list.length !== ownIcons.length;
            ownIcons = list;
            // The list may still be open (typing went on meanwhile): show what arrived.
            if (grew && active?.mode === 'emoji' && viewRef) refresh(viewRef);
          },
          () => {},
        );
      }
      const k = t.query.normalize('NFC').toLowerCase();
      const own: Row[] = ownIcons
        .filter((i) => i.name.toLowerCase().includes(k))
        .slice(0, 5)
        .map((i) => ({
          img: i.url,
          label: i.name,
          hint: tr('내 아이콘'),
          pick: () => {
            close();
            options.insertIcon?.(view, t.from, t.to, i);
            view.focus();
          },
        }));
      return {
        note: '',
        rows: own.concat(findEmoji(t.query).map((e) => ({
          label: `${e.ch}  ${e.name}`,
          hint: '',
          pick: () => {
            close();
            view.dispatch(view.state.tr.insertText(e.ch, t.from, t.to));
            view.focus();
          },
        }))),
      };
    }
    const source = options.linkSource ?? null;
    const hash = t.query.indexOf('#');
    const link = (raw: string) => () => {
      close();
      options.insertLink(view, t.from, t.to, raw);
      view.focus();
    };
    if (hash >= 0) {
      const title = t.query.slice(0, hash).trim();
      const q = t.query.slice(hash + 1);
      let list: string[] | undefined;
      if (!title) list = ownHeadings(view.state.doc);
      else {
        list = headingCache.get(title);
        if (!list && source) {
          void source.headings(title).then(
            (h) => headingCache.set(title, h),
            () => headingCache.set(title, []),
          ).then(() => viewRef && refresh(viewRef));
        }
      }
      if (!list) return { rows: [], note: source ? tr('제목 불러오는 중…') : tr('이 문서의 제목만 고를 수 있습니다: [[#') };
      const hits = match(list, q);
      return {
        note: hits.length ? '' : list.length ? tr('맞는 제목이 없습니다') : title ? tr('‘{title}’ 문서에 제목 줄이 없습니다', { title }) : tr('이 문서에 제목 줄이 없습니다'),
        rows: hits.slice(0, MAX_ROWS).map((h) => ({ label: h, hint: title ? title : tr('이 문서'), pick: link(`${title}#${h}`) })),
      };
    }
    if (source && !titlesAsked) {
      titlesAsked = true;
      void source.titles().then(
        (list) => (titles = list),
        () => (titles = []),
      ).then(() => viewRef && refresh(viewRef));
      void source.records?.().then(
        (list) => (records = list),
        () => {},
      ).then(() => viewRef && refresh(viewRef));
    }
    const out: Row[] = [];
    if (ownHeadings(view.state.doc).length > 0 && tr('이 문서의 제목').toLowerCase().includes(t.query.trim().toLowerCase())) {
      const dive = () => setText(view, t, '[[#');
      out.push({ label: tr('이 문서의 제목으로 이동…'), hint: '#', pick: dive, dive });
    }
    for (const title of match(titles ?? [], t.query).slice(0, 6)) {
      out.push({ label: title, hint: ONE_DOC, pick: link(title), dive: () => setText(view, t, `[[${title}#`) });
    }
    // Claude Code records, by number or by a word of the title.
    const k = t.query.normalize('NFC').toLowerCase().trim();
    for (const r of records.filter((r) => !k || r.code.toLowerCase().includes(k) || r.title.toLowerCase().includes(k)).slice(0, k ? 6 : 3)) {
      const text = `${r.code} ${r.title.replace(/[[\]|\n]/g, ' ').trim()}`.trim();
      out.push({ label: text, hint: isKorean ? '기록' : 'Record', pick: link(`${r.code}|${text}`) });
    }
    const typed = t.query.trim();
    if (typed && !(titles ?? []).includes(typed) && !records.some((r) => r.code.toLowerCase() === k)) out.push({ label: tr('‘{title}’ 새 링크', { title: typed }), hint: tr('없는 문서'), pick: link(typed) });
    return { rows: out, note: out.length ? '' : source && titles === null ? tr('문서 목록 불러오는 중…') : tr('문서 제목을 입력하세요') };
  }

  function refresh(view: EditorView): void {
    const t = view.hasFocus() || box ? findTrigger(view.state) : null;
    if (!t || !view.editable) {
      dismissedFrom = -1;
      return close();
    }
    if (t.from === dismissedFrom) return close();
    dismissedFrom = -1;
    const changed = !active || active.mode !== t.mode || active.query !== t.query;
    active = t;
    const built = build(view, t);
    rows = built.rows;
    if (changed) selected = 0;
    selected = Math.min(selected, Math.max(0, rows.length - 1));
    if (rows.length === 0 && !built.note) return void (box?.remove(), (box = null));

    if (!box) {
      box = document.createElement('div');
      box.className = 'ws-suggest';
      box.setAttribute('role', 'listbox');
      document.body.append(box);
    }
    box.replaceChildren();
    rows.forEach((row, i) => {
      const el = document.createElement('div');
      el.className = 'ws-suggest-row' + (i === selected ? ' on' : '');
      el.setAttribute('role', 'option');
      el.setAttribute('aria-selected', String(i === selected));
      const label = document.createElement('span');
      label.className = 'l';
      label.textContent = row.label;
      const hint = document.createElement('span');
      hint.className = 'h';
      hint.textContent = row.hint;
      if (row.img) {
        const pic = document.createElement('img');
        pic.className = 'i';
        pic.src = row.img;
        pic.alt = '';
        el.append(pic);
      }
      el.append(label, hint);
      el.addEventListener('mousedown', (e) => {
        e.preventDefault();
        row.pick();
      });
      box!.append(el);
    });
    const foot = document.createElement('div');
    foot.className = 'ws-suggest-foot';
    foot.textContent = built.note || (t.mode === 'emoji' ? tr('↑↓ 고르기 · Enter 넣기') : t.mode === 'link' ? (rows.some((r) => r.dive) ? tr('Enter 넣기 · Tab 제목 줄 고르기 · Esc 닫기') : tr('Enter 넣기 · Esc 닫기')) : tr('↑↓ 고르기 · Enter 넣기 · Esc 닫기'));
    box.append(foot);
    box.querySelector('.on')?.scrollIntoView?.({ block: 'nearest' });

    let at = { left: 0, bottom: 0, top: 0 };
    try {
      at = view.coordsAtPos(t.from);
    } catch {
      // no layout (tests): the list stays where it is
    }
    const h = box.offsetHeight;
    const below = at.bottom + 6 + h <= window.innerHeight || at.top - 6 - h < 0;
    box.style.left = `${Math.max(8, Math.min(at.left, window.innerWidth - box.offsetWidth - 8))}px`;
    box.style.top = `${below ? at.bottom + 6 : at.top - 6 - h}px`;
  }

  const plugin = new Plugin({
    key: new PluginKey('ws-suggest'),
    view: (view) => {
      viewRef = view;
      const onBlur = (): void => close();
      view.dom.addEventListener('blur', onBlur);
      return {
        update: (v) => refresh(v),
        destroy: () => {
          view.dom.removeEventListener('blur', onBlur);
          viewRef = null;
          close();
        },
      };
    },
  });

  return {
    plugin,
    onKey(view, e) {
      if (!active || !box) return false;
      if (e.key === 'Escape') {
        dismissedFrom = active.from;
        close();
        e.preventDefault();
        return true;
      }
      if (rows.length === 0) return false;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        selected = (selected + (e.key === 'ArrowDown' ? 1 : rows.length - 1)) % rows.length;
        e.preventDefault();
        refresh(view);
        return true;
      }
      if (e.key === 'Enter' && !e.shiftKey) {
        e.preventDefault();
        rows[selected].pick();
        return true;
      }
      if (e.key === 'Tab' && !e.shiftKey) {
        e.preventDefault();
        (rows[selected].dive ?? rows[selected].pick)();
        return true;
      }
      return false;
    },
  };
}
