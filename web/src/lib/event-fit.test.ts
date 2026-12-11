import { describe, expect, it } from 'vitest';
import { MIN_RECORDED_PX, boxHeight, drawnBox, drawnEndMs, eventFit, eventSize, joinCloseSpans, minDrawnMs } from './event-fit';

const min = (n: number) => n * 60_000;

describe('timetable box content', () => {
  it('measures a box from its length', () => {
    expect(boxHeight(0, min(30), 26)).toBe(26);
    expect(boxHeight(0, min(60), 26)).toBe(52);
    expect(boxHeight(min(10), 0, 26)).toBe(0);
  });
  it('drops the text of very short session spans and keeps one line for short ones', () => {
    expect(eventSize(0, min(5), 26)).toBe('tiny');
    expect(eventSize(0, min(13), 26)).toBe('tiny');
    // an item without an end is drawn 15 minutes long: it keeps its one line
    expect(eventSize(0, min(15), 26)).toBe('short');
    expect(eventSize(0, min(17), 26)).toBe('short');
    expect(eventSize(0, min(30), 26)).toBe('short');
    expect(eventSize(0, min(45), 26)).toBe('full');
  });
  it('shows the project only when a title line still fits above it', () => {
    // 45 minutes = 39px: time row + one title line, no room for the project
    expect(eventFit(0, min(45), true, 26)).toEqual({ lines: 1, project: false });
    // one hour = 52px: time + one title line + project
    expect(eventFit(0, min(60), true, 26)).toEqual({ lines: 1, project: true });
    // two hours: several title lines
    expect(eventFit(0, min(120), true, 26)).toEqual({ lines: 4, project: true });
    expect(eventFit(0, min(120), false, 26)).toEqual({ lines: 5, project: false });
  });
  it('never asks for less than one title line', () => {
    expect(eventFit(0, min(35), false, 26).lines).toBe(1);
  });
});

describe('recorded spans as drawn', () => {
  const iso = (m: number) => new Date(Date.UTC(2026, 11, 9, 0, 0, 0) + min(m)).toISOString().replace(/\.\d{3}Z$/, 'Z');
  const ev = (id: string, item: string | null, a: number, b: number) => ({ id, item, start: iso(a), end: iso(b) });
  const keyOf = (e: { item: string | null }) => e.item;

  it('stretches a short span to one text line and leaves long ones alone', () => {
    // 3 minutes would be 2.6px; drawn it is at least 16px, which is a one-line box
    const end = drawnEndMs(0, min(3), MIN_RECORDED_PX, 26);
    expect(boxHeight(0, end, 26)).toBeGreaterThanOrEqual(MIN_RECORDED_PX);
    expect(boxHeight(0, end, 26)).toBeLessThan(MIN_RECORDED_PX + 0.02);
    expect(eventSize(0, end, 26)).toBe('short');
    expect(drawnEndMs(0, min(45), MIN_RECORDED_PX, 26)).toBe(min(45));
    // a start without an end comes from the server 15 minutes long (13px): still one line
    expect(eventSize(0, drawnEndMs(0, min(15)), 26)).toBe('short');
    // a taller slot needs fewer minutes for the same height
    expect(minDrawnMs(16, 40)).toBeLessThan(minDrawnMs(16, 26));
  });

  it('keeps a stretched box inside the day it belongs to', () => {
    const midnight = min(24 * 60);
    // 14:00-14:03: grows downwards
    expect(drawnBox(min(840), min(843), midnight)).toEqual({ startMs: min(840), endMs: drawnEndMs(min(840), min(843)) });
    // 23:55-23:58: would end at 00:13 tomorrow; ends at midnight and grows upwards instead
    const late = drawnBox(min(1435), min(1438), midnight);
    expect(late.endMs).toBe(midnight);
    expect(late.startMs).toBe(midnight - minDrawnMs());
    expect(eventSize(late.startMs, late.endMs)).toBe('short');
    // 23:40-01:15 really crosses midnight, and 23:00-23:50 is long enough: both untouched
    expect(drawnBox(min(1420), min(1515), midnight)).toEqual({ startMs: min(1420), endMs: min(1515) });
    expect(drawnBox(min(1380), min(1430), midnight)).toEqual({ startMs: min(1380), endMs: min(1430) });
  });

  it('joins spans of one entry that are less than ten minutes apart', () => {
    const out = joinCloseSpans([ev('a', 'e1', 0, 4), ev('b', 'e1', 9, 34), ev('c', 'e1', 60, 90)], keyOf);
    expect(out.map((s) => [s.first.id, s.startMs, s.endMs, s.count])).toEqual([
      ['a', Date.parse(iso(0)), Date.parse(iso(34)), 2],
      ['c', Date.parse(iso(60)), Date.parse(iso(90)), 1],
    ]);
    // the pause is not counted as activity
    expect(out[0].activeMs).toBe(min(4 + 25));
  });

  it('also joins a span that starts inside the minimum height of the previous box', () => {
    // 0-2 is drawn until about 18.5 minutes; the next span at 15 would otherwise sit beside it
    const out = joinCloseSpans([ev('a', 'e1', 0, 2), ev('b', 'e1', 15, 50)], keyOf);
    expect(out).toHaveLength(1);
    expect(out[0].endMs).toBe(Date.parse(iso(50)));
    // 20 minutes later is a box of its own
    expect(joinCloseSpans([ev('a', 'e1', 0, 2), ev('b', 'e1', 20, 50)], keyOf)).toHaveLength(2);
  });

  it('keeps other entries and unkeyed events (planned blocks) apart, ordered by start', () => {
    const out = joinCloseSpans([ev('p2', null, 5, 35), ev('x', 'e2', 3, 6), ev('a', 'e1', 0, 4), ev('p1', null, 0, 30), ev('b', 'e1', 6, 8)], keyOf);
    expect(out.map((s) => `${s.first.id}:${s.count}`)).toEqual(['a:2', 'p1:1', 'x:1', 'p2:1']);
  });

  it('copes with unsorted, overlapping and broken input', () => {
    const out = joinCloseSpans([ev('b', 'e1', 10, 20), ev('a', 'e1', 0, 30), { id: 'bad', item: 'e1', start: 'x', end: 'y' }], keyOf);
    expect(out).toHaveLength(1);
    expect(out[0].first.id).toBe('a');
    expect(out[0].endMs).toBe(Date.parse(iso(30)));
    expect(joinCloseSpans([], keyOf)).toEqual([]);
  });
});
