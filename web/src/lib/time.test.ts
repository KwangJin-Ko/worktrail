import { describe, expect, it } from 'vitest';
import {
  addDays, addMonths, daysUntil, editedLocalInput, floatingToInstant, fmtDateLong, fmtDayRange, fmtMinutes, fmtTime, fmtTimeRange, fromLocalInput, fromWall,
  instantToFloating, isDateStr, journalDateOf, monthRange, toIsoUtc, toLocalInput, toWall, zoneOffsetMinutes,
} from './time';

const SEOUL = 'Asia/Seoul';
const NY = 'America/New_York';

describe('zone conversion', () => {
  it('reads wall time in the owner zone', () => {
    expect(toWall('2026-12-09T01:40:00Z', SEOUL)).toEqual({ y: 2026, m: 12, d: 9, h: 10, mi: 40, s: 0 });
    expect(fmtTime('2026-12-08T15:05:00Z', SEOUL)).toBe('00:05');
  });

  it('round-trips wall time back to the instant', () => {
    const d = fromWall({ y: 2026, m: 12, d: 9, h: 10, mi: 40, s: 0 }, SEOUL);
    expect(toIsoUtc(d)).toBe('2026-12-09T01:40:00Z');
  });

  it('handles a zone with DST on both sides of the change', () => {
    expect(zoneOffsetMinutes(Date.parse('2026-07-01T12:00:00Z'), NY)).toBe(-240);
    expect(zoneOffsetMinutes(Date.parse('2026-12-01T12:00:00Z'), NY)).toBe(-300);
    expect(toIsoUtc(fromWall({ y: 2026, m: 7, d: 1, h: 9, mi: 0, s: 0 }, NY))).toBe('2026-07-01T13:00:00Z');
    expect(toIsoUtc(fromWall({ y: 2026, m: 12, d: 1, h: 9, mi: 0, s: 0 }, NY))).toBe('2026-12-01T14:00:00Z');
    // The morning after the autumn change (2026-11-01 02:00 EDT -> 01:00 EST)
    expect(toIsoUtc(fromWall({ y: 2026, m: 11, d: 1, h: 9, mi: 0, s: 0 }, NY))).toBe('2026-11-01T14:00:00Z');
  });

  it('converts datetime-local values in the owner zone', () => {
    expect(toLocalInput('2026-12-09T01:40:00Z', SEOUL)).toBe('2026-12-09T10:40');
    expect(fromLocalInput('2026-12-09T10:40', SEOUL)).toBe('2026-12-09T01:40:00Z');
    expect(fromLocalInput('', SEOUL)).toBeNull();
    expect(toLocalInput(null, SEOUL)).toBe('');
  });

  it('floating dates keep the zone wall clock in local getters', () => {
    const f = instantToFloating('2026-12-09T01:40:00Z', SEOUL);
    expect([f.getFullYear(), f.getMonth() + 1, f.getDate(), f.getHours(), f.getMinutes()]).toEqual([2026, 12, 9, 10, 40]);
    expect(toIsoUtc(floatingToInstant(f, SEOUL))).toBe('2026-12-09T01:40:00Z');
  });
});

describe('journal day', () => {
  it('keeps work past midnight on the previous day until the boundary hour', () => {
    // 02:30 KST on the 10th belongs to the 9th with a 04:00 boundary
    expect(journalDateOf('2026-12-09T17:30:00Z', SEOUL, 4)).toBe('2026-12-09');
    // 04:00 KST starts the 10th
    expect(journalDateOf('2026-12-09T19:00:00Z', SEOUL, 4)).toBe('2026-12-10');
    expect(journalDateOf('2026-12-09T17:30:00Z', SEOUL, 0)).toBe('2026-12-10');
  });
});

describe('formatting', () => {
  it('formats ranges and minutes in Korean', () => {
    expect(fmtTimeRange('2026-12-09T00:10:00Z', '2026-12-09T02:42:00Z', SEOUL)).toBe('09:10–11:42');
    expect(fmtTimeRange('2026-12-09T00:10:00Z', null, SEOUL)).toBe('09:10');
    expect(fmtMinutes(85)).toBe('1시간 25분');
    expect(fmtMinutes(120)).toBe('2시간');
    expect(fmtMinutes(40)).toBe('40분');
    expect(fmtMinutes(null)).toBe('0분');
    expect(fmtDateLong('2026-12-09')).toBe('2026년 12월 9일 (수)');
  });
});

describe('date strings', () => {
  it('validates', () => {
    expect(isDateStr('2026-12-09')).toBe(true);
    expect(isDateStr('2026-02-30')).toBe(false);
    expect(isDateStr('today')).toBe(false);
    expect(isDateStr(null)).toBe(false);
  });
  it('adds days and months across boundaries', () => {
    expect(addDays('2026-12-31', 1)).toBe('2027-01-01');
    expect(addDays('2026-03-01', -1)).toBe('2026-02-28');
    expect(addMonths('2026-01-31', 1)).toBe('2026-02-28');
    expect(addMonths('2026-12-09', 1)).toBe('2027-01-09');
    expect(addMonths('2026-01-09', -1)).toBe('2025-12-09');
  });
  it('lists the days of a month', () => {
    const r = monthRange('2026-12-09');
    expect(r.from).toBe('2026-12-01');
    expect(r.to).toBe('2026-12-31');
    expect(r.days).toHaveLength(31);
    expect(monthRange('2028-02-10').days).toHaveLength(29);
  });
});

describe('editedLocalInput', () => {
  it('reports an untouched control as not edited, even though it shows no seconds', () => {
    const iso = '2026-12-09T07:26:03.935Z'; // 16:26:03 in Seoul
    expect(toLocalInput(iso, SEOUL)).toBe('2026-12-09T16:26');
    expect(editedLocalInput('2026-12-09T16:26', iso, SEOUL)).toBeUndefined();
  });
  it('gives the new instant for an edited control and null for a cleared one', () => {
    const iso = '2026-12-09T07:26:03.935Z';
    expect(editedLocalInput('2026-12-09T16:40', iso, SEOUL)).toBe('2026-12-09T07:40:00Z');
    expect(editedLocalInput('', iso, SEOUL)).toBeNull();
    expect(editedLocalInput('', null, SEOUL)).toBeUndefined();
    expect(editedLocalInput('2026-12-09T09:00', null, SEOUL)).toBe('2026-12-09T00:00:00Z');
  });
});

describe('fmtDayRange', () => {
  it('gives days, not the 00:00–23:59 of a whole day', () => {
    expect(fmtDayRange('2026-12-21T15:00:00Z', '2026-12-31T14:59:00Z', SEOUL)).toBe('12/22–12/31');
    expect(fmtDayRange('2026-12-21T15:00:00Z', '2026-12-22T14:59:00Z', SEOUL)).toBe('12/22');
    expect(fmtDayRange('2026-12-21T15:00:00Z', null, SEOUL)).toBe('12/22');
    expect(fmtDayRange(null, null, SEOUL)).toBe('');
  });
});

describe('daysUntil', () => {
  it('counts calendar days in the zone, not hours', () => {
    const now = Date.parse('2026-12-23T14:30:00Z'); // 23:30 in Seoul
    expect(daysUntil('2026-12-23T14:59:00Z', now, SEOUL)).toBe(0);
    expect(daysUntil('2026-12-23T15:10:00Z', now, SEOUL)).toBe(1);
    expect(daysUntil('2026-12-17T14:59:00Z', now, SEOUL)).toBe(-6);
    expect(daysUntil('2027-01-01T00:00:00Z', now, SEOUL)).toBe(9);
  });
});
