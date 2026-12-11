import { describe, expect, it } from 'vitest';
import { codeLang, highlightHtml, highlightRanges } from './code-highlight';

describe('colors of code', () => {
  it('knows five languages and their usual short names', () => {
    expect(['python', 'py', 'C++', 'cpp', 'html', 'css', 'js', 'javascript'].map(codeLang)).toEqual(['python', 'python', 'cpp', 'cpp', 'html', 'css', 'javascript', 'javascript']);
    expect(['', 'sql', 'text', undefined].map(codeLang)).toEqual(['', '', '', '']);
  });
  it('marks the words by what they are', () => {
    const code = 'def f(x):\n    return "a<b" # 주석';
    const words = highlightRanges(code, 'python').map((r) => [code.slice(r.from, r.to), r.cls]);
    expect(words).toContainEqual(['def', 'hljs-keyword']);
    expect(words).toContainEqual(['"a<b"', 'hljs-string']);
    expect(words).toContainEqual(['# 주석', 'hljs-comment']);
  });
  it('gives nothing for a language it does not know', () => {
    expect(highlightRanges('select 1', 'sql')).toEqual([]);
    expect(highlightHtml('select 1', 'sql')).toBeNull();
  });
  it('never lets code through as markup', () => {
    expect(highlightHtml('<script>alert(1)</script>', 'html')).not.toContain('<script>');
  });
});
