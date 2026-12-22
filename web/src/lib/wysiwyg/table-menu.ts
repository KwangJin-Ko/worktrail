// While the caret is in a table, a small bar above it adds a row above or below, a column on the
// left or right, and deletes the row, the column or the whole table. The first row is Markdown's
// header row: nothing goes above it and it is not deleted on its own (a table without it is no
// Markdown table), and a table keeps at least one row below it and one column.
import { Plugin, PluginKey, TextSelection, type EditorState, type Transaction } from '@milkdown/kit/prose/state';
import { addColumnAfter, addColumnBefore, deleteColumn, deleteRow, deleteTable, isInTable, selectedRect, TableMap } from '@milkdown/kit/prose/tables';
import type { Node as ProseNode } from '@milkdown/kit/prose/model';
import type { EditorView } from '@milkdown/kit/prose/view';
import { tr } from '../i18n';

export type TableAction = 'rowAbove' | 'rowBelow' | 'colLeft' | 'colRight' | 'deleteRow' | 'deleteCol' | 'deleteTable';
type Dispatch = ((tx: Transaction) => void) | undefined;

/** A new body row at row index `at`; each cell takes the alignment (and width) of its column. */
function addRow(state: EditorState, dispatch: Dispatch, before: boolean): boolean {
  if (!isInTable(state)) return false;
  const rect = selectedRect(state);
  const at = before ? rect.top : rect.bottom;
  const rowType = state.schema.nodes.table_row;
  const cellType = state.schema.nodes.table_cell;
  if (at === 0 || !rowType || !cellType) return false;
  if (dispatch) {
    const { table, tableStart, map } = rect;
    let pos = tableStart;
    for (let i = 0; i < at; i++) pos += table.child(i).nodeSize;
    const cells: ProseNode[] = [];
    for (let col = 0; col < map.width; col++) {
      const ref = table.nodeAt(map.map[col]);
      const attrs: Record<string, unknown> = {};
      for (const key of Object.keys(cellType.spec.attrs ?? {})) {
        if (ref && key in ref.attrs && key !== 'colspan' && key !== 'rowspan') attrs[key] = ref.attrs[key];
      }
      const cell = cellType.createAndFill(attrs);
      if (cell) cells.push(cell);
    }
    const tx = state.tr.insert(pos, rowType.create(null, cells));
    dispatch(caretInto(tx, tableStart, at, rect.left).scrollIntoView());
  }
  return true;
}

/** Puts the caret in the cell at (row, col) of the table starting at `tableStart`: typing goes on in the new cell. */
function caretInto(tx: Transaction, tableStart: number, row: number, col: number): Transaction {
  const table = tx.doc.nodeAt(tableStart - 1);
  if (!table) return tx;
  const map = TableMap.get(table);
  if (row >= map.height || col >= map.width) return tx;
  const cell = tableStart + map.positionAt(row, col, table);
  return tx.setSelection(TextSelection.near(tx.doc.resolve(cell + 1)));
}

/** A column on one side of the caret's; the caret moves into it. */
function addColumn(state: EditorState, dispatch: Dispatch, before: boolean): boolean {
  const command = before ? addColumnBefore : addColumnAfter;
  if (!dispatch) return command(state);
  const rect = selectedRect(state);
  return command(state, (tx) => dispatch(caretInto(tx, rect.tableStart, rect.top, before ? rect.left : rect.right).scrollIntoView()));
}

function removeRow(state: EditorState, dispatch: Dispatch): boolean {
  if (!isInTable(state)) return false;
  const rect = selectedRect(state);
  // The header row stays, and so does one row below it.
  if (rect.top === 0 || rect.map.height - (rect.bottom - rect.top) < 2) return false;
  return deleteRow(state, dispatch);
}

const RUN: Record<TableAction, (state: EditorState, dispatch: Dispatch) => boolean> = {
  rowAbove: (s, d) => addRow(s, d, true),
  rowBelow: (s, d) => addRow(s, d, false),
  colLeft: (s, d) => addColumn(s, d, true),
  colRight: (s, d) => addColumn(s, d, false),
  deleteRow: removeRow,
  deleteCol: deleteColumn,
  deleteTable,
};

/** Whether the action can be done here; with a dispatch, does it. */
export function tableAction(action: TableAction, state: EditorState, dispatch?: Dispatch): boolean {
  return isInTable(state) && RUN[action](state, dispatch);
}

/** Labels are looked up when the bar is made, so they follow the language chosen at that time. */
const BUTTONS = (): { action: TableAction; label: string; title: string; danger?: boolean }[] => [
  { action: 'rowAbove', label: tr('↑ 행'), title: tr('위에 행 추가') },
  { action: 'rowBelow', label: tr('↓ 행'), title: tr('아래에 행 추가') },
  { action: 'colLeft', label: tr('← 열'), title: tr('왼쪽에 열 추가') },
  { action: 'colRight', label: tr('→ 열'), title: tr('오른쪽에 열 추가') },
  { action: 'deleteRow', label: tr('행 삭제'), title: tr('이 행 삭제'), danger: true },
  { action: 'deleteCol', label: tr('열 삭제'), title: tr('이 열 삭제'), danger: true },
  { action: 'deleteTable', label: tr('표 삭제'), title: tr('표 전체 삭제'), danger: true },
];

class TableBar {
  private bar: HTMLElement;
  private buttons = new Map<TableAction, HTMLButtonElement>();

  constructor(private view: EditorView) {
    this.bar = document.createElement('div');
    this.bar.className = 'ws-table-bar';
    this.bar.setAttribute('role', 'toolbar');
    this.bar.setAttribute('aria-label', tr('표 편집'));
    this.bar.hidden = true;
    for (const b of BUTTONS()) {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = b.danger ? 'danger' : '';
      button.textContent = b.label;
      button.title = b.title;
      // The editor keeps its focus and selection: the action works on the cell the caret is in.
      button.addEventListener('mousedown', (e) => e.preventDefault());
      button.addEventListener('click', () => {
        tableAction(b.action, this.view.state, this.view.dispatch);
        this.view.focus();
      });
      this.buttons.set(b.action, button);
      this.bar.append(button);
    }
    this.view.dom.addEventListener('blur', this.onBlur);
    // Focus alone is no transaction: show the bar for a caret that is already in a table.
    this.view.dom.addEventListener('focus', this.onFocus);
  }

  private onFocus = (): void => this.update();

  private onBlur = (): void => {
    // A press on the bar does not take the focus, so a blur means the editor was left.
    this.hide();
  };

  private hide(): void {
    this.bar.hidden = true;
  }

  update(): void {
    const { view } = this;
    const state = view.state;
    if (!view.editable || !view.hasFocus() || !isInTable(state)) return this.hide();
    const host = view.dom.parentElement;
    const wrapper = view.nodeDOM(selectedRect(state).tableStart - 1) as HTMLElement | null;
    if (!host || !wrapper?.getBoundingClientRect) return this.hide();
    if (this.bar.parentElement !== host) host.append(this.bar);
    for (const [action, button] of this.buttons) button.disabled = !tableAction(action, state);
    this.bar.hidden = false;
    const box = wrapper.getBoundingClientRect();
    const origin = host.getBoundingClientRect();
    let top = box.top - origin.top - this.bar.offsetHeight - 4;
    // At the very top of the document there is no room above the table: the bar goes below it.
    if (top < 0) top = box.bottom - origin.top + 4;
    this.bar.style.top = `${Math.round(top)}px`;
    this.bar.style.left = `${Math.round(Math.max(0, box.left - origin.left))}px`;
  }

  destroy(): void {
    this.view.dom.removeEventListener('blur', this.onBlur);
    this.view.dom.removeEventListener('focus', this.onFocus);
    this.bar.remove();
  }
}

export function tableMenuPlugin(): Plugin {
  return new Plugin({
    key: new PluginKey('ws-table-menu'),
    view(view) {
      const bar = new TableBar(view);
      bar.update();
      return { update: () => bar.update(), destroy: () => bar.destroy() };
    },
  });
}
