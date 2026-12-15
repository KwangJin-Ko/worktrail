// Prompts no person typed in the session: a task the session that started it handed
// over, a message from another session, a report of a session this one started, a
// background task's notification. The server stores them as what they say plus who sent
// them (`from`); these helpers name them on the screen.
import { tr } from './i18n';
import type { Facts, PromptFrom } from './types';

const LABEL: Record<string, () => string> = {
  handoff: () => tr('맡긴 일'),
  message: () => tr('세션 메시지'),
  report: () => tr('세션 보고'),
  waiting: () => tr('답 기다림'),
  task: () => tr('작업 알림'),
};

const MEANING: Record<string, () => string> = {
  handoff: () => tr('이 세션을 시작한 다른 세션이 맡긴 일입니다. 사람이 이 세션에 직접 쓴 글이 아닙니다.'),
  message: () => tr('다른 세션이 이 세션에 보낸 메시지입니다.'),
  report: () => tr('이 세션이 시작한 다른 세션이 한 차례 일을 끝내고 보낸 보고입니다.'),
  waiting: () => tr('이 세션이 시작한 다른 세션이 보고하고 사용자의 답을 기다리고 있습니다.'),
  task: () => tr('이 세션이 뒤에서 돌린 작업(명령, 워크플로, 모니터)이 끝났거나 알린 내용입니다.'),
};

/** The sender as the owner knows it: `coordinator` is the Claude app conversation that
 *  starts sessions on this computer. */
export function senderName(name: string | undefined): string {
  if (!name) return '';
  return name === 'coordinator' ? tr('Claude 앱 대화') : name;
}

/** Short label of a delivered prompt, with the sender when known: "맡긴 일 · 측정". */
export function deliveredLabel(from: PromptFrom): string {
  const label = (LABEL[from.kind] ?? (() => tr('전달됨')))();
  const name = senderName(from.name);
  return name ? `${label} · ${name}` : label;
}

/** What a delivered prompt is, in a sentence (for the tooltip). */
export function deliveredMeaning(from: PromptFrom): string {
  return (MEANING[from.kind] ?? (() => tr('다른 세션이나 Claude Code 가 전달한 글입니다.')))();
}

/** The session that started this one and handed it its task, when its first prompt is
 *  such a task. */
export function handedOverBy(facts: Facts | null | undefined): PromptFrom | null {
  const first = facts?.prompts[0]?.from;
  return first && first.kind === 'handoff' ? first : null;
}
