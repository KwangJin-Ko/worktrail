// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest';
import { arrowAt, arrowInput } from './arrows';

describe('arrowAt', () => {
  it('finds the arrow the text ends in', () => {
    expect(arrowAt('->')?.ch).toBe('→');
    expect(arrowAt('a <-')?.ch).toBe('←');
    expect(arrowAt('A->')?.ch).toBe('→');
  });
  it('nothing for other text', () => {
    expect(arrowAt('')).toBeNull();
    expect(arrowAt('-')).toBeNull();
    expect(arrowAt('<')).toBeNull();
    expect(arrowAt('=>')).toBeNull();
    expect(arrowAt('-> a')).toBeNull();
  });
  it('nothing while a `code` span is still open', () => {
    expect(arrowAt('see `a->')).toBeNull();
    expect(arrowAt('see `a` and b->')?.ch).toBe('→');
  });
});

describe('arrowInput', () => {
  let destroy: (() => void) | undefined;
  afterEach(() => {
    destroy?.();
    document.body.innerHTML = '';
  });

  function box(): { input: HTMLInputElement; seen: string[] } {
    const input = document.createElement('input');
    document.body.append(input);
    destroy = arrowInput(input).destroy;
    const seen: string[] = [];
    input.addEventListener('input', () => seen.push(input.value));
    return { input, seen };
  }
  /** What the browser does for one typed character. */
  function type(input: HTMLInputElement, text: string): void {
    for (const ch of text) {
      const at = input.selectionStart ?? input.value.length;
      input.setRangeText(ch, at, input.selectionEnd ?? at, 'end');
      input.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: ch }));
    }
  }
  /** Backspace: the default deletes one character unless the handler took it. */
  function backspace(input: HTMLInputElement): void {
    const e = new KeyboardEvent('keydown', { key: 'Backspace', bubbles: true, cancelable: true });
    if (!input.dispatchEvent(e)) return;
    const at = input.selectionStart ?? 0;
    if (at === 0) return;
    input.setRangeText('', at - 1, at, 'end');
    input.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'deleteContentBackward' }));
  }

  it('turns -> and <- into arrows and tells bind:value', () => {
    const { input, seen } = box();
    type(input, 'a -> b <-');
    expect(input.value).toBe('a → b ←');
    expect(seen.at(-1)).toBe('a → b ←');
    expect(input.selectionStart).toBe(input.value.length);
  });

  it('turns them in the middle of the text, keeping the caret after the arrow', () => {
    const { input } = box();
    type(input, 'ab');
    input.setSelectionRange(1, 1);
    type(input, '->');
    expect(input.value).toBe('a→b');
    expect(input.selectionStart).toBe(2);
  });

  it('Backspace right after puts the typed characters back', () => {
    const { input, seen } = box();
    type(input, 'x ->');
    backspace(input);
    expect(input.value).toBe('x ->');
    expect(seen.at(-1)).toBe('x ->');
    // and the next Backspace deletes as usual
    backspace(input);
    expect(input.value).toBe('x -');
  });

  it('a Backspace after more typing deletes as usual', () => {
    const { input } = box();
    type(input, '<-a');
    backspace(input);
    backspace(input);
    expect(input.value).toBe('');
  });

  it('pasted text is left as it is', () => {
    const { input } = box();
    input.value = 'a->b';
    input.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertFromPaste' }));
    expect(input.value).toBe('a->b');
  });
});
