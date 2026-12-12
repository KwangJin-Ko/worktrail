// @vitest-environment jsdom
// Sizes of a table in the editor: read from and written as the comment line after the table.
import { afterEach, describe, expect, it } from 'vitest';
import { createWysiwyg, type WysiwygHandle } from './editor';

let handle: WysiwygHandle | null = null;
let changes: string[] = [];
async function open(value: string): Promise<WysiwygHandle> {
  const root = document.createElement('div');
  document.body.append(root);
  changes = [];
  handle = await createWysiwyg(root, { value, onChange: (md) => changes.push(md) });
  return handle;
}
afterEach(async () => {
  await handle?.destroy();
  handle = null;
  document.body.innerHTML = '';
});

const TABLE = '| 가 | 나 |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n';
const SIZED = `앞 문단\n\n${TABLE}\n<!-- table-size cols=120,240 rows=-,60 -->\n\n뒤 문단\n`;

function rows(h: WysiwygHandle): { pos: number; height: unknown }[] {
  const out: { pos: number; height: unknown }[] = [];
  h.view.state.doc.descendants((node, pos) => {
    if (node.type.name.startsWith('table_') && node.type.name.endsWith('row')) out.push({ pos, height: node.attrs.height });
  });
  return out;
}
function headerCells(h: WysiwygHandle): { pos: number; colwidth: unknown }[] {
  const out: { pos: number; colwidth: unknown }[] = [];
  h.view.state.doc.descendants((node, pos) => {
    if (node.type.name === 'table_header') out.push({ pos, colwidth: node.attrs.colwidth });
  });
  return out;
}

describe('a table with sizes', () => {
  it('opens with them, shows no comment, and is returned as written', async () => {
    const h = await open(SIZED);
    expect(headerCells(h).map((c) => c.colwidth)).toEqual([[120], [240]]);
    expect(rows(h).map((r) => r.height)).toEqual([null, 60, null]);
    expect(h.view.dom.textContent).not.toContain('table-size');
    h.flush();
    expect(h.getMarkdown()).toBe(SIZED);
    expect(changes).toEqual([]);
  });

  it('writes a new height and width into the comment line', async () => {
    const h = await open(SIZED);
    const { state } = h.view;
    const row = rows(h)[2];
    const cell = headerCells(h)[0];
    h.view.dispatch(
      state.tr
        .setNodeMarkup(row.pos, undefined, { ...state.doc.nodeAt(row.pos)!.attrs, height: 48 })
        .setNodeMarkup(cell.pos, undefined, { ...state.doc.nodeAt(cell.pos)!.attrs, colwidth: [90] }),
    );
    h.flush();
    expect(h.getMarkdown()).toBe(SIZED.replace('|---|---|', '| - | - |').replace('cols=120,240 rows=-,60', 'cols=90,240 rows=-,60,48'));
  });

  it('gets its first size, and loses the line with its last', async () => {
    const h = await open(TABLE);
    let row = rows(h)[1];
    h.view.dispatch(h.view.state.tr.setNodeMarkup(row.pos, undefined, { height: 70 }));
    h.flush();
    const EDITED = TABLE.replace('|---|---|', '| - | - |');
    expect(h.getMarkdown()).toBe(`${EDITED}\n<!-- table-size rows=-,70 -->\n`);
    row = rows(h)[1];
    h.view.dispatch(h.view.state.tr.setNodeMarkup(row.pos, undefined, { height: null }));
    h.flush();
    // Back to what it was: the table is returned as it was written.
    expect(h.getMarkdown()).toBe(TABLE);
  });

  it('leaves another comment after a table alone', async () => {
    const body = `${TABLE}\n<!-- 그냥 주석 -->\n`;
    const h = await open(body);
    h.flush();
    expect(h.getMarkdown()).toBe(body);
  });
});
