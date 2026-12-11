// The Gantt works in whole days of the owner's time zone; the server stores instants.
// These helpers convert between the two without losing the time of day of a task.
import { fromWall, toIsoUtc, toWall, type Wall } from './time';

/** Local-midnight "floating" dates for the chart. The end is exclusive, so a task covers its last day. */
export function toChartDates(startIso: string, endIso: string | null, tz: string): { start: Date; end: Date } {
  const s = toWall(startIso, tz);
  const start = new Date(s.y, s.m - 1, s.d);
  let end = new Date(s.y, s.m - 1, s.d + 1);
  if (endIso) {
    const e = toWall(endIso, tz);
    const atMidnight = e.h === 0 && e.mi === 0 && e.s === 0;
    end = new Date(e.y, e.m - 1, e.d + (atMidnight ? 0 : 1));
    if (end.getTime() <= start.getTime()) end = new Date(s.y, s.m - 1, s.d + 1);
  }
  return { start, end };
}

/** Whole calendar days from a to b (floating dates), independent of DST in the browser zone. */
export function daysBetween(a: Date, b: Date): number {
  const ua = Date.UTC(a.getFullYear(), a.getMonth(), a.getDate());
  const ub = Date.UTC(b.getFullYear(), b.getMonth(), b.getDate());
  return Math.round((ub - ua) / 86_400_000);
}

function shiftDays(w: Wall, days: number): Wall {
  const t = new Date(Date.UTC(w.y, w.m - 1, w.d + days, w.h, w.mi, w.s));
  return { y: t.getUTCFullYear(), m: t.getUTCMonth() + 1, d: t.getUTCDate(), h: t.getUTCHours(), mi: t.getUTCMinutes(), s: t.getUTCSeconds() };
}

/**
 * Apply a drag/resize measured in days (start moved by dStart, end by dEnd) to the stored instants,
 * keeping their wall-clock time of day.
 */
export function fromChartDates(
  startIso: string,
  endIso: string | null,
  dStart: number,
  dEnd: number,
  tz: string,
): { start_at: string; end_at: string | null } {
  const s = toWall(startIso, tz);
  const start_at = dStart === 0 ? startIso : toIsoUtc(fromWall(shiftDays(s, dStart), tz));
  let end_at = endIso;
  if (endIso) {
    if (dEnd !== 0) end_at = toIsoUtc(fromWall(shiftDays(toWall(endIso, tz), dEnd), tz));
  } else if (dEnd !== dStart) {
    // The task had no end and was resized: its chart end was "start day + 1" (exclusive midnight).
    end_at = toIsoUtc(fromWall(shiftDays({ ...s, h: 0, mi: 0, s: 0 }, 1 + dEnd), tz));
  }
  return { start_at, end_at };
}
