// Time helpers. Timestamps on the wire are RFC 3339 UTC; the UI shows them in the OWNER's
// time zone (from GET /me), not the browser's, so the journal reads the same from any machine.
import { isKorean, tr } from './i18n';

export interface Wall {
  y: number;
  m: number; // 1..12
  d: number;
  h: number;
  mi: number;
  s: number;
}

const partsCache = new Map<string, Intl.DateTimeFormat>();
function partsFmt(tz: string): Intl.DateTimeFormat {
  let f = partsCache.get(tz);
  if (!f) {
    f = new Intl.DateTimeFormat('en-US', {
      timeZone: tz,
      hourCycle: 'h23',
      year: 'numeric',
      month: 'numeric',
      day: 'numeric',
      hour: 'numeric',
      minute: 'numeric',
      second: 'numeric',
    });
    partsCache.set(tz, f);
  }
  return f;
}

/** Wall-clock fields of an instant in a time zone. */
export function toWall(instant: Date | string | number, tz: string): Wall {
  const d = instant instanceof Date ? instant : new Date(instant);
  const out: Record<string, number> = {};
  for (const p of partsFmt(tz).formatToParts(d)) {
    if (p.type !== 'literal') out[p.type] = Number(p.value);
  }
  return { y: out.year, m: out.month, d: out.day, h: out.hour % 24, mi: out.minute, s: out.second };
}

function wallAsUtcMs(w: Wall): number {
  return Date.UTC(w.y, w.m - 1, w.d, w.h, w.mi, w.s);
}

/** Offset of the zone at an instant, in minutes (east positive). */
export function zoneOffsetMinutes(instantMs: number, tz: string): number {
  return Math.round((wallAsUtcMs(toWall(instantMs, tz)) - Math.floor(instantMs / 1000) * 1000) / 60000);
}

/** The instant at which the zone's wall clock shows the given fields. */
export function fromWall(w: Wall, tz: string): Date {
  const guess = wallAsUtcMs(w);
  // Two passes settle the offset across a DST change.
  let off = zoneOffsetMinutes(guess, tz);
  let t = guess - off * 60000;
  off = zoneOffsetMinutes(t, tz);
  t = guess - off * 60000;
  return new Date(t);
}

const pad = (n: number, len = 2) => String(n).padStart(len, '0');

/** RFC 3339 UTC with second precision, e.g. 2026-12-09T01:40:00Z */
export function toIsoUtc(d: Date): string {
  return d.toISOString().replace(/\.\d{3}Z$/, 'Z');
}

export function wallDateStr(w: Pick<Wall, 'y' | 'm' | 'd'>): string {
  return `${pad(w.y, 4)}-${pad(w.m)}-${pad(w.d)}`;
}

/** Value for <input type="datetime-local"> showing the instant in the zone. */
export function toLocalInput(iso: string | null, tz: string): string {
  if (!iso) return '';
  const w = toWall(iso, tz);
  return `${wallDateStr(w)}T${pad(w.h)}:${pad(w.mi)}`;
}

/** Parse a datetime-local value as wall time in the zone; '' gives null. */
export function fromLocalInput(value: string, tz: string): string | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})/.exec(value);
  if (!m) return null;
  return toIsoUtc(fromWall({ y: +m[1], m: +m[2], d: +m[3], h: +m[4], mi: +m[5], s: 0 }, tz));
}

/**
 * What a datetime-local control means for a stored instant: `undefined` when the control still shows
 * `iso` (it only has minute precision, so an untouched field must not be written back - that would
 * drop the seconds and count as an edit), otherwise the new instant, or null when it was cleared.
 */
export function editedLocalInput(value: string, iso: string | null, tz: string): string | null | undefined {
  if (value === toLocalInput(iso, tz)) return undefined;
  return fromLocalInput(value, tz);
}

/** HH:mm in the zone. */
export function fmtTime(iso: string | null, tz: string): string {
  if (!iso) return '';
  const w = toWall(iso, tz);
  return `${pad(w.h)}:${pad(w.mi)}`;
}

/** "09:10–11:42" (the end is omitted when missing). */
export function fmtTimeRange(start: string | null, end: string | null, tz: string): string {
  const a = fmtTime(start, tz);
  const b = fmtTime(end, tz);
  if (a && b) return `${a}–${b}`;
  return a || b || '';
}

/** "12/22–12/31" for something that takes whole days; "12/22" for one day or without an end. */
export function fmtDayRange(start: string | null, end: string | null, tz: string): string {
  const day = (iso: string | null): string => {
    if (!iso) return '';
    const w = toWall(iso, tz);
    return `${w.m}/${w.d}`;
  };
  const a = day(start);
  const b = day(end);
  return a && b && a !== b ? `${a}–${b}` : a || b;
}

/** Calendar days from now to an instant in the zone: 0 = today, negative = past. */
export function daysUntil(iso: string, now: number, tz: string): number {
  const day = (t: string | number): number => {
    const w = toWall(t, tz);
    return Date.UTC(w.y, w.m - 1, w.d) / 86_400_000;
  };
  return day(iso) - day(now);
}

/** "1시간 25분", "40분", "0분" (English: "1h 25m", "40m", "0m") */
export function fmtMinutes(min: number | null | undefined): string {
  const n = Math.max(0, Math.round(min ?? 0));
  const h = Math.floor(n / 60);
  const m = n % 60;
  if (h && m) return tr('{h}시간 {m}분', { h, m });
  if (h) return tr('{h}시간', { h });
  return tr('{m}분', { m });
}

const WEEKDAYS = isKorean ? ['일', '월', '화', '수', '목', '금', '토'] : ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const MONTHS_EN = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** "12월" (English: "Dec"); m is 1..12. */
export function monthLabel(m: number): string {
  return isKorean ? `${m}월` : MONTHS_EN[m - 1];
}

/** "2026년" (English: "2026") */
export function yearLabel(y: number): string {
  return isKorean ? `${y}년` : String(y);
}

/** "2026년 12월" (English: "Dec 2026") */
export function fmtYearMonth(y: number, m: number): string {
  return isKorean ? `${y}년 ${m}월` : `${MONTHS_EN[m - 1]} ${y}`;
}

/** "12월 9일" (English: "Dec 9") */
export function fmtMonthDay(m: number, d: number): string {
  return isKorean ? `${m}월 ${d}일` : `${MONTHS_EN[m - 1]} ${d}`;
}

export function parseDateStr(s: string): { y: number; m: number; d: number } | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(s);
  if (!m) return null;
  const y = +m[1], mo = +m[2], d = +m[3];
  const t = new Date(Date.UTC(y, mo - 1, d));
  if (t.getUTCFullYear() !== y || t.getUTCMonth() !== mo - 1 || t.getUTCDate() !== d) return null;
  return { y, m: mo, d };
}

export function isDateStr(s: string | undefined | null): s is string {
  return !!s && parseDateStr(s) !== null;
}

export function weekdayOf(dateStr: string): number {
  const p = parseDateStr(dateStr);
  if (!p) return 0;
  return new Date(Date.UTC(p.y, p.m - 1, p.d)).getUTCDay();
}

/** "2026년 12월 9일 (수)" (English: "Wed, Dec 9, 2026") */
export function fmtDateLong(dateStr: string): string {
  const p = parseDateStr(dateStr);
  if (!p) return dateStr;
  if (!isKorean) return `${WEEKDAYS[weekdayOf(dateStr)]}, ${MONTHS_EN[p.m - 1]} ${p.d}, ${p.y}`;
  return `${p.y}년 ${p.m}월 ${p.d}일 (${WEEKDAYS[weekdayOf(dateStr)]})`;
}

/** "12월 9일 (수)" (English: "Wed, Dec 9") */
export function fmtDateShort(dateStr: string): string {
  const p = parseDateStr(dateStr);
  if (!p) return dateStr;
  if (!isKorean) return `${WEEKDAYS[weekdayOf(dateStr)]}, ${MONTHS_EN[p.m - 1]} ${p.d}`;
  return `${p.m}월 ${p.d}일 (${WEEKDAYS[weekdayOf(dateStr)]})`;
}

export function weekdayLabel(dateStr: string): string {
  return WEEKDAYS[weekdayOf(dateStr)];
}

export function addDays(dateStr: string, n: number): string {
  const p = parseDateStr(dateStr);
  if (!p) return dateStr;
  const t = new Date(Date.UTC(p.y, p.m - 1, p.d + n));
  return wallDateStr({ y: t.getUTCFullYear(), m: t.getUTCMonth() + 1, d: t.getUTCDate() });
}

/** First and last day of the month containing dateStr. */
export function monthRange(dateStr: string): { from: string; to: string; days: string[] } {
  const p = parseDateStr(dateStr)!;
  const last = new Date(Date.UTC(p.y, p.m, 0)).getUTCDate();
  const days: string[] = [];
  for (let d = 1; d <= last; d++) days.push(wallDateStr({ y: p.y, m: p.m, d }));
  return { from: days[0], to: days[days.length - 1], days };
}

export function addMonths(dateStr: string, n: number): string {
  const p = parseDateStr(dateStr)!;
  const first = new Date(Date.UTC(p.y, p.m - 1 + n, 1));
  const last = new Date(Date.UTC(first.getUTCFullYear(), first.getUTCMonth() + 1, 0)).getUTCDate();
  return wallDateStr({ y: first.getUTCFullYear(), m: first.getUTCMonth() + 1, d: Math.min(p.d, last) });
}

/**
 * The journal day an instant belongs to: the owner's local date, where a new day starts at
 * `boundaryHour` (04:00 by default) so work past midnight stays on the same day.
 */
export function journalDateOf(instant: Date | string | number, tz: string, boundaryHour: number): string {
  const d = instant instanceof Date ? instant : new Date(instant);
  const w = toWall(d.getTime() - boundaryHour * 3600_000, tz);
  return wallDateStr(w);
}

/** A JS Date whose LOCAL getters show the zone's wall clock (for widgets that only know local dates). */
export function instantToFloating(iso: string | Date, tz: string): Date {
  const w = toWall(iso, tz);
  return new Date(w.y, w.m - 1, w.d, w.h, w.mi, w.s);
}

/** Inverse of instantToFloating. */
export function floatingToInstant(d: Date, tz: string): Date {
  return fromWall(
    { y: d.getFullYear(), m: d.getMonth() + 1, d: d.getDate(), h: d.getHours(), mi: d.getMinutes(), s: d.getSeconds() },
    tz,
  );
}

/** "12월 9일 14:02" (English: "Dec 9, 14:02") for revision lists and save stamps. */
export function fmtDateTime(iso: string | null, tz: string): string {
  if (!iso) return '';
  const w = toWall(iso, tz);
  if (!isKorean) return `${MONTHS_EN[w.m - 1]} ${w.d}, ${pad(w.h)}:${pad(w.mi)}`;
  return `${w.m}월 ${w.d}일 ${pad(w.h)}:${pad(w.mi)}`;
}
