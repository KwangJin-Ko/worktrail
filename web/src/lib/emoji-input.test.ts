// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { emojiInput, emojiTrigger } from './emoji-input';

describe('icons in a plain text box', () => {
  it('finds the word after a colon at the caret', () => {
    expect(emojiTrigger('회의 :완료', 6)).toEqual({ query: '완료', from: 3 });
    expect(emojiTrigger(':로', 2)).toEqual({ query: '로', from: 0 });
    expect(emojiTrigger('10:30', 5)).toBeNull();
    expect(emojiTrigger('a :', 3)).toBeNull();
  });
  it('puts the chosen icon in place of the word and tells the page', () => {
    const input = document.createElement('input');
    document.body.append(input);
    const action = emojiInput(input);
    let heard = 0;
    input.addEventListener('input', () => heard++);
    input.value = '배포 :완료';
    input.setSelectionRange(6, 6);
    input.dispatchEvent(new Event('input'));
    expect(document.querySelectorAll('.ws-suggest-row').length).toBeGreaterThan(0);
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', cancelable: true }));
    expect(input.value).toBe('배포 ✅');
    expect(document.querySelector('.ws-suggest')).toBeNull();
    expect(heard).toBe(2);
    action.destroy();
  });
});
