// Tables whose columns and rows can be sized by dragging: the right edge of a column, the bottom
// edge of a row (a double click on a row's edge gives its height back). The sizes are stored in
// a comment line after the table (see lib/table-sizes.ts), so the table itself stays Markdown.
import { columnResizingPlugin, tableEditingPlugin, tableHeaderRowSchema, tableHeaderSchema, tableRowSchema, tableSchema } from '@milkdown/kit/preset/gfm';
import { Plugin, PluginKey } from '@milkdown/kit/prose/state';
import type { EditorView } from '@milkdown/kit/prose/view';
import type { Node as ProseNode } from '@milkdown/kit/prose/model';
import { $prose, $remark } from '@milkdown/kit/utils';
import { gfmTableToMarkdown } from 'mdast-util-gfm-table';
import { formatTableSizes, parseTableSizes } from '../table-sizes';

interface MdNode {
  type: string;
  value?: string;
  children?: MdNode[];
  position?: { start: unknown; end: unknown };
  width?: number | null;
  height?: number | null;
  sizeLine?: string;
}

/** Takes the comment line after a table into the table: its cells and rows get their sizes. */
export function attachTableSizes(parent: MdNode): void {
  const kids = parent.children;
  if (!kids) return;
  for (let i = 0; i < kids.length; i++) {
    const node = kids[i];
    const next = kids[i + 1];
    // A line of HTML comes as itself or, from the editor's own reader, inside a paragraph.
    const html = next?.type === 'paragraph' && next.children?.length === 1 ? next.children[0] : next;
    const sizes = node.type === 'table' && html?.type === 'html' ? parseTableSizes(html.value ?? '') : null;
    if (sizes) {
      node.children?.forEach((row, r) => {
        row.height = sizes.rows[r] ?? null;
        if (r === 0) row.children?.forEach((cell, c) => (cell.width = sizes.cols[c] ?? null));
      });
      // The table now reaches to the end of its comment line: unedited, both are kept as written.
      if (node.position && next.position) node.position = { start: node.position.start, end: next.position.end };
      kids.splice(i + 1, 1);
    } else attachTableSizes(node);
  }
}

const baseTable = gfmTableToMarkdown({ tablePipeAlign: false }).handlers!.table as (...a: unknown[]) => string;
const sizedTable = {
  handlers: {
    table: (node: MdNode, ...rest: unknown[]) => {
      const text = baseTable(node, ...rest);
      return node.sizeLine ? `${text}\n\n${node.sizeLine}` : text;
    },
  },
};
const remarkTableSizes = $remark('remarkTableSizes', () =>
  function (this: { data(): Record<string, unknown[] | undefined> }) {
    (this.data().toMarkdownExtensions ??= []).push(sizedTable);
    return (tree: MdNode) => attachTableSizes(tree);
  } as never,
);

const px = (v: unknown): number | null => (typeof v === 'number' && v > 0 ? Math.round(v) : null);

const sizedTableSchema = tableSchema.extendSchema((prev) => (ctx) => {
  const base = prev(ctx);
  return {
    ...base,
    toMarkdown: {
      match: base.toMarkdown.match,
      runner: (state, node) => {
        const first = node.content.firstChild;
        if (!first) return;
        const align: (string | null)[] = [];
        const cols: (number | null)[] = [];
        first.content.forEach((cell) => {
          align.push(cell.attrs.alignment as string);
          cols.push(px((cell.attrs.colwidth as number[] | null)?.[0]));
        });
        const rows: (number | null)[] = [];
        node.content.forEach((row) => rows.push(px(row.attrs.height)));
        const sizeLine = formatTableSizes({ cols, rows });
        state.openNode('table', undefined, { align, ...(sizeLine ? { sizeLine } : {}) });
        state.next(node.content);
        state.closeNode();
      },
    },
  };
});

const rowDom = (header: boolean) => (node: ProseNode) =>
  ['tr', { ...(header ? { 'data-is-header': 'true' } : {}), ...(node.attrs.height ? { style: `height: ${node.attrs.height}px` } : {}) }, 0] as const;
const rowHeight = (dom: unknown): number | null => px(parseFloat((dom as HTMLElement).style.height));

const sizedHeaderRow = tableHeaderRowSchema.extendSchema((prev) => (ctx) => {
  const base = prev(ctx);
  return {
    ...base,
    attrs: { ...base.attrs, height: { default: null } },
    parseDOM: [
      { tag: 'tr[data-is-header]', getAttrs: (dom) => ({ height: rowHeight(dom) }) },
      { tag: 'tr', getAttrs: (dom) => ((dom as HTMLElement).querySelector('th') ? { height: rowHeight(dom) } : false) },
    ],
    toDOM: rowDom(true) as never,
    parseMarkdown: {
      match: base.parseMarkdown.match,
      runner: (state, node, type) => {
        const align = node.align as (string | null)[];
        const children = (node.children as MdNode[]).map((x, i) => ({ ...x, align: align[i], isHeader: node.isHeader }));
        state.openNode(type, { height: px(node.height) }).next(children as never).closeNode();
      },
    },
  };
});

const sizedRow = tableRowSchema.extendSchema((prev) => (ctx) => {
  const base = prev(ctx);
  return {
    ...base,
    attrs: { ...base.attrs, height: { default: null } },
    parseDOM: [{ tag: 'tr', getAttrs: (dom) => ({ height: rowHeight(dom) }) }],
    toDOM: rowDom(false) as never,
    parseMarkdown: {
      match: base.parseMarkdown.match,
      runner: (state, node, type) => {
        const align = node.align as (string | null)[];
        const children = (node.children as MdNode[]).map((x, i) => ({ ...x, align: align[i] }));
        state.openNode(type, { height: px(node.height) }).next(children as never).closeNode();
      },
    },
  };
});

const sizedHeaderCell = tableHeaderSchema.extendSchema((prev) => (ctx) => {
  const base = prev(ctx);
  return {
    ...base,
    parseMarkdown: {
      match: base.parseMarkdown.match,
      runner: (state, node, type) => {
        const width = px(node.width);
        state.openNode(type, { alignment: node.align, ...(width ? { colwidth: [width] } : {}) });
        state.openNode(state.schema.nodes.paragraph);
        state.next(node.children as never);
        state.closeNode();
        state.closeNode();
      },
    },
  };
});

const EDGE = 4;
const MIN_ROW = 24;

/** Dragging the bottom edge of a row sets its height. */
function rowResizePlugin(): Plugin {
  let armed: HTMLTableRowElement | null = null;
  let dragging = false;
  const arm = (view: EditorView, tr: HTMLTableRowElement | null): void => {
    armed = tr;
    view.dom.classList.toggle('ws-row-resize', tr !== null);
  };
  const rowAt = (view: EditorView, tr: HTMLTableRowElement): { pos: number; node: ProseNode } | null => {
    const pos = view.posAtDOM(tr, 0) - 1;
    const node = pos >= 0 ? view.state.doc.nodeAt(pos) : null;
    return node && (node.type.name === 'table_row' || node.type.name === 'table_header_row') ? { pos, node } : null;
  };
  const setHeight = (view: EditorView, pos: number, height: number | null): void => {
    const node = view.state.doc.nodeAt(pos);
    if (node && 'height' in node.attrs && node.attrs.height !== height) view.dispatch(view.state.tr.setNodeMarkup(pos, undefined, { ...node.attrs, height }));
  };
  const press = (view: EditorView, event: MouseEvent): boolean => {
    const tr = armed;
    const row = tr && event.button === 0 ? rowAt(view, tr) : null;
    if (!tr || !row) return false;
    event.preventDefault();
    // Before the editor's own handlers: a press on the edge must not start a selection of cells.
    event.stopPropagation();
    dragging = true;
    const box = tr.getBoundingClientRect();
    const startY = event.clientY;
    let height = box.height;
    // The editor owns the row's element, so the new edge is shown by a line of its own.
    const line = document.createElement('div');
    line.className = 'ws-row-resize-line';
    const table = tr.closest('table')?.getBoundingClientRect() ?? box;
    Object.assign(line.style, { left: `${table.left}px`, width: `${table.width}px`, top: `${box.bottom}px` });
    document.body.append(line);
    const move = (e: MouseEvent): void => {
      height = Math.max(MIN_ROW, Math.round(box.height + e.clientY - startY));
      line.style.top = `${box.top + height}px`;
    };
    const up = (): void => {
      window.removeEventListener('mousemove', move);
      window.removeEventListener('mouseup', up);
      line.remove();
      dragging = false;
      arm(view, null);
      if (Math.abs(height - box.height) >= 2) setHeight(view, row.pos, height);
    };
    window.addEventListener('mousemove', move);
    window.addEventListener('mouseup', up);
    return true;
  };
  return new Plugin({
    key: new PluginKey('ws-row-resize'),
    view(view) {
      const down = (e: MouseEvent): void => void press(view, e);
      view.dom.addEventListener('mousedown', down, true);
      return { destroy: () => view.dom.removeEventListener('mousedown', down, true) };
    },
    props: {
      handleDOMEvents: {
        mousemove(view, event) {
          if (dragging || !view.editable) return false;
          const tr = (event.target as Element | null)?.closest?.('tr') as HTMLTableRowElement | null;
          const near = tr && view.dom.contains(tr) && Math.abs(event.clientY - tr.getBoundingClientRect().bottom) <= EDGE;
          arm(view, near ? tr : null);
          return false;
        },
        mouseleave(view) {
          if (!dragging) arm(view, null);
          return false;
        },
        dblclick(view) {
          const row = armed && rowAt(view, armed);
          if (!row) return false;
          setHeight(view, row.pos, null);
          return true;
        },
      },
    },
  });
}

// Sizing comes before the plugin for cell selections, so a drag on an edge selects no cells.
export const tableSizes = [remarkTableSizes, sizedTableSchema, sizedHeaderRow, sizedRow, sizedHeaderCell, $prose(() => rowResizePlugin()), columnResizingPlugin, tableEditingPlugin].flat();
