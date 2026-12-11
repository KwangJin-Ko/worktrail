// Korean labels for wire enums, in one place.
import { isKorean, tr } from './i18n';
import type { Item, Kind, Source, WorkState } from './types';

export const KIND_LABEL: Record<Kind, string> = {
  entry: tr('일지'),
  page: tr('문서'),
  task: tr('태스크'),
  block: tr('시간 블록'),
  day: tr('하루 메모'),
};

/** The view an item kind lives in. */
export const VIEW_OF: Record<Kind, { route: string; label: string }> = {
  entry: { route: 'journal', label: tr('일지') },
  day: { route: 'journal', label: tr('일지') },
  page: { route: 'pages', label: tr('문서') },
  task: { route: 'gantt', label: tr('간트') },
  block: { route: 'timetable', label: tr('타임테이블') },
};

export const SOURCE_LABEL: Record<Source, string> = {
  manual: tr('직접 작성'),
  claude_code: 'Claude Code',
  claude_chat: tr('Claude 채팅'),
  import: tr('가져오기'),
};

/** Board columns, left to right. */
export const WORK_STATES: readonly WorkState[] = ['planning', 'todo', 'doing', 'ops', 'done', 'cancelled'];
export const WORK_STATE_LABEL: Record<WorkState, string> = {
  planning: tr('기획'),
  todo: tr('대기'),
  doing: tr('진행 중'),
  ops: tr('운영'),
  done: tr('완료'),
  // '취소' alone is also the button "Cancel", so the state is not looked up by that key.
  cancelled: isKorean ? '취소' : 'Cancelled',
};
export function isWorkState(v: unknown): v is WorkState {
  return typeof v === 'string' && (WORK_STATES as readonly string[]).includes(v);
}

/** A task's status is its progress state, so the two share their labels. */
export const TASK_STATUS_LABEL: Record<string, string> = WORK_STATE_LABEL;

/** Short kind marker on a board card. */
export const BOARD_KIND_LABEL: Record<Kind, string> = {
  entry: tr('일지'),
  task: tr('할 일'),
  page: tr('문서'),
  block: tr('블록'),
  day: tr('메모'),
};

export const ENTRY_STATUS_LABEL: Record<string, string> = {
  live: tr('세션 진행 중'),
  final: tr('마감'),
  trivial: tr('사소함'),
};

export const LOCKED_FIELD_LABEL: Record<string, string> = {
  title: tr('제목'),
  body_md: tr('본문'),
  start_at: tr('시작'),
  end_at: tr('끝'),
  project: tr('프로젝트'),
  tags: tr('태그'),
};

/** How an entry came to be, for the "자동 생성 / 직접 수정" marker. */
export function originOf(item: Pick<Item, 'source' | 'locked_fields'>): { label: string; cls: string; title: string } {
  if (item.source === 'manual') return { label: tr('직접 작성'), cls: '', title: tr('직접 쓴 칸입니다') };
  if (item.locked_fields.length > 0) {
    const fields = item.locked_fields.map((f) => LOCKED_FIELD_LABEL[f] ?? f).join(', ');
    return { label: tr('직접 수정'), cls: 'edited', title: tr('직접 고친 항목: {fields}. 자동 갱신은 이 항목을 건너뜁니다.', { fields }) };
  }
  return { label: tr('자동 생성'), cls: 'auto', title: tr('자동으로 기록된 내용입니다. 틀리거나 낙관적일 수 있습니다.') };
}

/** Where an item opens in the UI. */
export function itemHref(item: Pick<Item, 'id' | 'kind' | 'local_date' | 'start_at'>): string {
  switch (item.kind) {
    case 'page':
      return `/pages/${encodeURIComponent(item.id)}`;
    case 'task':
      return `/gantt?task=${encodeURIComponent(item.id)}`;
    case 'block':
      return `/timetable?item=${encodeURIComponent(item.id)}${item.start_at ? `&at=${encodeURIComponent(item.start_at)}` : ''}`;
    case 'entry':
      return item.local_date ? `/journal/${item.local_date}?item=${encodeURIComponent(item.id)}` : '/journal';
    case 'day':
      return item.local_date ? `/journal/${item.local_date}` : '/journal';
  }
}

/** The number of an item (CC-12 for a Claude Code session, a document number), or ''. */
/** The owner's own word for a document below another (`props.code_tag`), or ''. */
export function codeTagOf(item: { props?: Record<string, unknown> | null } | null | undefined): string {
  const c = item?.props?.code_tag;
  return typeof c === 'string' ? c.trim() : '';
}
/** The part of a document's number that is its own: `TRIP-1-2` below `TRIP-1` → `2`. */
export function ownCodePart(code: string, parentCode: string): string {
  return parentCode && code.startsWith(`${parentCode}-`) ? code.slice(parentCode.length + 1) : code;
}
export function codeOf(item: { props?: Record<string, unknown> | null } | null | undefined): string {
  const c = item?.props?.code;
  return typeof c === 'string' ? c.trim() : '';
}
