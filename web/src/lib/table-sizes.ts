// Sizes of a table: the widths of its columns and the heights of its rows, in pixels. Markdown
// has no place for them, so they are kept in a comment line right after the table:
//   <!-- table-size cols=120,-,240 rows=-,60 -->
// ("-" = not set). Elsewhere the comment is not shown and the table is a plain table.
export interface TableSizes {
  cols: (number | null)[];
  rows: (number | null)[];
}

const LINE = /^<!--\s*table-size((?:\s+(?:cols|rows)=[\d,\-]*)*)\s*-->$/;
const MIN = 16;
const MAX = 4000;

const list = (s: string | undefined): (number | null)[] =>
  s === undefined || s === ''
    ? []
    : s.split(',').map((v) => {
        const n = Number(v);
        return v !== '' && Number.isFinite(n) && n >= MIN && n <= MAX ? Math.round(n) : null;
      });

/** The sizes a comment line holds; null when the line is not such a comment. */
export function parseTableSizes(line: string): TableSizes | null {
  const m = LINE.exec(line.trim());
  if (!m) return null;
  return { cols: list(/\scols=([\d,\-]*)/.exec(m[1])?.[1]), rows: list(/\srows=([\d,\-]*)/.exec(m[1])?.[1]) };
}

const trimmed = (a: (number | null)[]): (number | null)[] => {
  let n = a.length;
  while (n > 0 && a[n - 1] === null) n--;
  return a.slice(0, n);
};

/** The comment line for these sizes; '' when nothing is set (then no line is written). */
export function formatTableSizes(sizes: TableSizes): string {
  const part = (name: string, a: (number | null)[]): string => {
    const t = trimmed(a);
    return t.length ? ` ${name}=${t.map((v) => (v === null ? '-' : String(Math.round(v)))).join(',')}` : '';
  };
  const body = part('cols', sizes.cols) + part('rows', sizes.rows);
  return body ? `<!-- table-size${body} -->` : '';
}
