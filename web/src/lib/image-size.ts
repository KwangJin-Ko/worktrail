// The width a picture is shown at is kept in its Markdown, after a bar at the end of its alt text:
// ![사진|320](/files/…) is "사진" shown 320 pixels wide (the way Obsidian writes it). A picture
// without a width is shown at its own size, never wider than the text.

export const MIN_IMAGE_WIDTH = 24;
export const MAX_IMAGE_WIDTH = 4000;

const SIZED = /^(.*?)\s*\|\s*(\d{1,5})\s*$/s;

/** A width that may be stored, or null for none (the picture's own size). */
export function imageWidth(value: unknown): number | null {
  const n = typeof value === 'string' ? Number(value) : value;
  if (typeof n !== 'number' || !Number.isFinite(n) || n <= 0) return null;
  return Math.min(MAX_IMAGE_WIDTH, Math.max(MIN_IMAGE_WIDTH, Math.round(n)));
}

/** The alt text of the Markdown split into the name and the width written after it. */
export function splitImageAlt(alt: string): { alt: string; width: number | null } {
  const m = SIZED.exec(alt);
  if (!m) return { alt, width: null };
  const width = imageWidth(Number(m[2]));
  return width ? { alt: m[1], width } : { alt, width: null };
}

/** The alt text to write for a picture with this name and width. */
export function joinImageAlt(alt: string, width: unknown): string {
  const w = imageWidth(width);
  return w ? `${alt}|${w}` : alt;
}
