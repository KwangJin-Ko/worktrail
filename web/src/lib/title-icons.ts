// A title is plain text; ":name:" in it stands for one of the owner's own icons, drawn as a
// picture wherever the title is shown.
import type { CustomIcon } from './api';

export type TitlePart = string | CustomIcon;

const TOKEN = /:([^\s:]{1,24}):/g;

/** The title cut into text and icons. A ":name:" that names no icon stays text. */
export function titleParts(text: string, icons: readonly CustomIcon[]): TitlePart[] {
  if (icons.length === 0 || !text.includes(':')) return text ? [text] : [];
  const byName = new Map(icons.map((i) => [i.name, i]));
  const parts: TitlePart[] = [];
  let at = 0;
  for (const m of text.matchAll(TOKEN)) {
    const icon = byName.get(m[1]);
    if (!icon) continue;
    if (m.index > at) parts.push(text.slice(at, m.index));
    parts.push(icon);
    at = m.index + m[0].length;
  }
  if (at < text.length) parts.push(text.slice(at));
  return parts;
}

/** True when the title holds at least one icon. */
export const hasTitleIcon = (text: string, icons: readonly CustomIcon[]): boolean => titleParts(text, icons).some((p) => typeof p !== 'string');
