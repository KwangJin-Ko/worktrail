// "->" and "<-" become arrows as they are typed; Backspace right after undoes it (Milkdown's own
// Backspace starts with undoInputRule). Not inside code blocks (InputRule's default), inline code,
// nor a `code` span still being typed (the rule itself: arrowAt).
import { InputRule } from '@milkdown/kit/prose/inputrules';
import { $inputRule } from '@milkdown/kit/utils';
import { ARROWS, arrowAt } from '../arrows';

const escape = (s: string): string => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

export const arrowInputRules = ARROWS.map((a) =>
  $inputRule(
    () =>
      new InputRule(
        new RegExp(`${escape(a.typed)}$`),
        (state, _match, start, end) => {
          const $start = state.doc.resolve(start);
          const before = $start.parent.textBetween(0, $start.parentOffset, undefined, '\ufffc') + a.typed;
          if (arrowAt(before) !== a) return null;
          return state.tr.insertText(a.ch, start, end);
        },
        { inCodeMark: false },
      ),
  ),
);
