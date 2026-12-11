import { describe, expect, it } from 'vitest';
import { daysBetween, fromChartDates, toChartDates } from './gantt-dates';

const SEOUL = 'Asia/Seoul';
const ymd = (d: Date) => [d.getFullYear(), d.getMonth() + 1, d.getDate(), d.getHours()];

describe('toChartDates', () => {
  it('covers the first and the last day of a task', () => {
    // 09:00 KST Dec 7 .. 18:00 KST Dec 9
    const { start, end } = toChartDates('2026-12-07T00:00:00Z', '2026-12-09T09:00:00Z', SEOUL);
    expect(ymd(start)).toEqual([2026, 12, 7, 0]);
    expect(ymd(end)).toEqual([2026, 12, 10, 0]);
    expect(daysBetween(start, end)).toBe(3);
  });
  it('treats an end at midnight as exclusive', () => {
    const { end } = toChartDates('2026-12-07T00:00:00Z', '2026-12-08T15:00:00Z', SEOUL); // 00:00 KST Dec 9
    expect(ymd(end)).toEqual([2026, 12, 9, 0]);
  });
  it('gives one day to tasks without an end or with an end before the start', () => {
    expect(daysBetween(...Object.values(toChartDates('2026-12-07T00:00:00Z', null, SEOUL)) as [Date, Date])).toBe(1);
    expect(daysBetween(...Object.values(toChartDates('2026-12-07T00:00:00Z', '2026-12-01T00:00:00Z', SEOUL)) as [Date, Date])).toBe(1);
  });
  it('uses the owner zone for the day, not UTC', () => {
    // 2026-12-06T16:00Z is 01:00 KST on Dec 7
    expect(ymd(toChartDates('2026-12-06T16:00:00Z', null, SEOUL).start)).toEqual([2026, 12, 7, 0]);
  });
});

describe('fromChartDates', () => {
  const start = '2026-12-07T00:00:00Z'; // 09:00 KST
  const end = '2026-12-09T09:00:00Z'; // 18:00 KST
  it('moves both ends and keeps the time of day', () => {
    expect(fromChartDates(start, end, 2, 2, SEOUL)).toEqual({ start_at: '2026-12-09T00:00:00Z', end_at: '2026-12-11T09:00:00Z' });
    expect(fromChartDates(start, end, -7, -7, SEOUL)).toEqual({ start_at: '2026-11-30T00:00:00Z', end_at: '2026-12-02T09:00:00Z' });
  });
  it('resizes one end only', () => {
    expect(fromChartDates(start, end, 0, 3, SEOUL)).toEqual({ start_at: start, end_at: '2026-12-12T09:00:00Z' });
    expect(fromChartDates(start, end, 1, 0, SEOUL)).toEqual({ start_at: '2026-12-08T00:00:00Z', end_at: end });
  });
  it('leaves untouched values byte-identical', () => {
    expect(fromChartDates(start, end, 0, 0, SEOUL)).toEqual({ start_at: start, end_at: end });
  });
  it('keeps a missing end missing on a plain move and creates one on resize', () => {
    expect(fromChartDates(start, null, 3, 3, SEOUL)).toEqual({ start_at: '2026-12-10T00:00:00Z', end_at: null });
    // resized to two days: Dec 7 and Dec 8 -> exclusive end at 00:00 KST Dec 9
    expect(fromChartDates(start, null, 0, 1, SEOUL)).toEqual({ start_at: start, end_at: '2026-12-08T15:00:00Z' });
  });
});
