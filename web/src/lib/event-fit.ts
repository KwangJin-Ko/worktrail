// How much of an event fits into its box in the timetable. Session spans are often only a few
// minutes long, so the content adapts to the height instead of being cut in half.

/** Pixels per 30-minute slot. At 26 a 900px window shows about 07:30-23:00 without hitting the end of the day. */
export const SLOT_HEIGHT = 26;

const TIME_ROW = 15; // px: the time row
const PROJECT_ROW = 14; // px: the project row
const TITLE_LINE = 16.2; // px: 12px text at line-height 1.35
const BOX_CHROME = 6; // px: vertical padding and border of a box

/** Height in pixels of a box from start to end (epoch milliseconds). */
export function boxHeight(startMs: number, endMs: number, slotHeight = SLOT_HEIGHT): number {
  return (Math.max(0, endMs - startMs) / 1_800_000) * slotHeight;
}

/**
 * 'tiny' boxes carry no text (the tooltip has it), 'short' ones a single line with start time and
 * title, 'full' ones a time row, the title and, if there is room, the project.
 * Recorded spans never come out 'tiny': they are drawn at least MIN_RECORDED_PX high (drawnEndMs).
 */
export function eventSize(startMs: number, endMs: number, slotHeight = SLOT_HEIGHT): 'tiny' | 'short' | 'full' {
  const px = boxHeight(startMs, endMs, slotHeight);
  // 15 minutes (13px) is the length the server gives an item without an end, so it must still say what it is.
  if (px < 12) return 'tiny';
  if (px < 34) return 'short';
  return 'full';
}

/** For a 'full' box: how many whole title lines fit below the time row, and whether the project row does too. */
export function eventFit(
  startMs: number,
  endMs: number,
  hasProject: boolean,
  slotHeight = SLOT_HEIGHT,
): { lines: number; project: boolean } {
  const room = boxHeight(startMs, endMs, slotHeight) - BOX_CHROME - TIME_ROW;
  // A one-hour block (52px) is the common case and just fits time, one title line and the project.
  const project = hasProject && room >= TITLE_LINE + PROJECT_ROW;
  return { lines: Math.max(1, Math.floor((room - (project ? PROJECT_ROW : 0)) / TITLE_LINE)), project };
}

/** A recorded span is drawn at least this high: one line of text (start time and title). */
export const MIN_RECORDED_PX = 16;
/** Spans of one entry with a pause shorter than this are drawn as one box. */
export const JOIN_GAP_MS = 10 * 60_000;

/** The shortest length a box can have and still be `minPx` high, in ms (whole seconds: the wire format has no fractions). */
export function minDrawnMs(minPx = MIN_RECORDED_PX, slotHeight = SLOT_HEIGHT): number {
  return Math.ceil((minPx / slotHeight) * 1800) * 1000;
}

/** Where a box ends on screen: its real end, or later so that it is at least `minPx` high. */
export function drawnEndMs(startMs: number, endMs: number, minPx = MIN_RECORDED_PX, slotHeight = SLOT_HEIGHT): number {
  return Math.max(endMs, startMs + minDrawnMs(minPx, slotHeight));
}

/**
 * The box of a recorded span as drawn: at least `minPx` high. Normally it grows downwards. A span
 * late in the evening would grow past `dayEndMs` (the midnight after its start) and leave a sliver
 * at the top of the next day, so there the box ends at midnight and grows upwards instead; the
 * label keeps the real start time. A span that really runs past midnight is not touched.
 */
export function drawnBox(
  startMs: number,
  endMs: number,
  dayEndMs: number,
  minPx = MIN_RECORDED_PX,
  slotHeight = SLOT_HEIGHT,
): { startMs: number; endMs: number } {
  const end = drawnEndMs(startMs, endMs, minPx, slotHeight);
  if (end === endMs || endMs > dayEndMs || end <= dayEndMs) return { startMs, endMs: end };
  return { startMs: Math.min(startMs, dayEndMs - minDrawnMs(minPx, slotHeight)), endMs: dayEndMs };
}

export interface DrawnSpan<T> {
  /** The first event of the group; its id and title stand for the box. */
  first: T;
  startMs: number;
  /** Real end of the last joined span (not stretched). */
  endMs: number;
  /** How many spans were joined. */
  count: number;
  /** Sum of the joined spans without the pauses between them. */
  activeMs: number;
}

/**
 * Groups events for drawing. Events for which `keyOf` gives the same non-null key (the spans of one
 * session entry) become one box when the next one starts within `gapMs` of the previous end, or
 * inside the room the previous box takes at its minimum height (`minMs`); otherwise two labelled
 * boxes of the same entry would sit side by side. Events with a null key stay as they are.
 * The result is ordered by start.
 */
export function joinCloseSpans<T extends { start: string; end: string }>(
  events: readonly T[],
  keyOf: (e: T) => string | null,
  gapMs = JOIN_GAP_MS,
  minMs = minDrawnMs(),
): DrawnSpan<T>[] {
  const sorted = events
    .map((e) => ({ e, startMs: Date.parse(e.start), endMs: Date.parse(e.end) }))
    .filter((x) => !Number.isNaN(x.startMs) && !Number.isNaN(x.endMs))
    .sort((a, b) => a.startMs - b.startMs);
  const out: DrawnSpan<T>[] = [];
  const open = new Map<string, DrawnSpan<T>>();
  for (const { e, startMs, endMs } of sorted) {
    const end = Math.max(startMs, endMs);
    const key = keyOf(e);
    const prev = key === null ? undefined : open.get(key);
    if (prev && startMs < Math.max(prev.endMs + gapMs, prev.startMs + minMs)) {
      prev.endMs = Math.max(prev.endMs, end);
      prev.count += 1;
      prev.activeMs += end - startMs;
      continue;
    }
    const span: DrawnSpan<T> = { first: e, startMs, endMs: end, count: 1, activeMs: end - startMs };
    out.push(span);
    if (key !== null) open.set(key, span);
  }
  return out;
}
