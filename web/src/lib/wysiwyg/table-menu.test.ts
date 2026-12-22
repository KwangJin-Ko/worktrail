// @vitest-environment jsdom
// The table bar's actions, on a real editor: what they do to the Markdown, and what the header
// row of a Markdown table does not allow.
import { afterEach, describe, expect, it } from 'vitest';
import { TextSelection } from '@milkdown/kit/prose/state';
import { createWysiwyg, type WysiwygHandle } from './editor';
import { tableAction, type TableAction } from './table-menu';

const TABLE = `| 이름 | 값 |
| :-- | --: |
| 가 | 1 |
| 나 | 2 |
`;

let handle: WysiwygHandle | null = null;

async function open(value: string): Promise<WysiwygHandle> {
  const root = document.createElement('div');
  document.body.append(root);
  handle = await createWysiwyg(root, { value, onChange: () => {} });
  return handle;
}

afterEach(async () => {
  await handle?.destroy();
  handle = null;
  document.body.innerHTML = '';
});

/** Puts the caret in the cell whose text is `text`. */
function caretIn(h: WysiwygHandle, text: string): void {
  let at = -1;
  h.view.state.doc.descendants((node, pos) => {
    if (at < 0 && node.isText && node.text === text) at = pos;
    return at < 0;
  });
  expect(at).toBeGreaterThan(0);
  h.view.dispatch(h.view.state.tr.setSelection(TextSelection.create(h.view.state.doc, at)));
}

function run(h: WysiwygHandle, action: TableAction): boolean {
  return tableAction(action, h.view.state, h.view.dispatch);
}

/** The table's lines without the trailing comment line the sizes may add. */
function lines(h: WysiwygHandle): string[] {
  return h
    .getMarkdown()
    .split('\n')
    .filter((l) => l.startsWith('|'))
    .map((l) => l.replace(/\s+/g, ' '));
}

describe('table bar', () => {
  it('adds a row above and below the caret, keeping each column’s alignment', async () => {
    const h = await open(TABLE);
    caretIn(h, '가');
    expect(run(h, 'rowAbove')).toBe(true);
    caretIn(h, '나');
    expect(run(h, 'rowBelow')).toBe(true);
    const out = lines(h);
    expect(out).toHaveLength(6);
    expect(out[2]).toMatch(/^\| +\| +\|$/);
    expect(out[3]).toContain('가');
    expect(out[4]).toContain('나');
    expect(out[5]).toMatch(/^\| +\| +\|$/);
    expect(out[1]).toMatch(/^\| :-+ \| -+: \|$/);
  });

  it('adds a column on either side and deletes rows and columns', async () => {
    const h = await open(TABLE);
    caretIn(h, '1');
    expect(run(h, 'colRight')).toBe(true);
    caretIn(h, '가');
    expect(run(h, 'colLeft')).toBe(true);
    expect(lines(h)[0].split('|').length - 2).toBe(4);
    caretIn(h, '가');
    expect(run(h, 'deleteCol')).toBe(true);
    caretIn(h, '2');
    expect(run(h, 'deleteRow')).toBe(true);
    const out = lines(h);
    expect(out).toHaveLength(3);
    expect(out[0].split('|').length - 2).toBe(3);
    expect(out[0]).not.toContain('이름');
    expect(out.join('\n')).not.toContain('2');
    expect(out[2]).toContain('1');
  });

  it('puts nothing above the header row and never deletes it or the last body row', async () => {
    const h = await open(TABLE);
    caretIn(h, '이름');
    expect(tableAction('rowAbove', h.view.state)).toBe(false);
    expect(tableAction('deleteRow', h.view.state)).toBe(false);
    expect(tableAction('rowBelow', h.view.state)).toBe(true);
    caretIn(h, '가');
    expect(run(h, 'deleteRow')).toBe(true);
    caretIn(h, '나');
    expect(tableAction('deleteRow', h.view.state)).toBe(false);
    expect(lines(h)).toHaveLength(3);
  });

  it('moves the caret into the new row or column, so typing goes there', async () => {
    const h = await open(TABLE);
    caretIn(h, '가');
    run(h, 'rowBelow');
    h.view.dispatch(h.view.state.tr.insertText('새 행'));
    caretIn(h, '1');
    run(h, 'colRight');
    h.view.dispatch(h.view.state.tr.insertText('새 열'));
    caretIn(h, '이름');
    run(h, 'colLeft');
    h.view.dispatch(h.view.state.tr.insertText('머리'));
    const out = lines(h);
    expect(out[0]).toMatch(/^\| 머리 \| 이름 \| 값 \| +\|$/);
    expect(out[2]).toMatch(/^\| +\| 가 \| 1 \| 새 열 \|$/);
    expect(out[3]).toMatch(/^\| +\| 새 행 \| +\| +\|$/);
  });

  it('deletes the whole table, and does nothing outside a table', async () => {
    const h = await open(`앞 문단\n\n${TABLE}`);
    caretIn(h, '앞 문단');
    for (const a of ['rowAbove', 'colLeft', 'deleteTable'] as const) expect(tableAction(a, h.view.state)).toBe(false);
    caretIn(h, '2');
    expect(run(h, 'deleteTable')).toBe(true);
    expect(h.getMarkdown()).not.toContain('|');
    expect(h.getMarkdown()).toContain('앞 문단');
  });
});
