import { describe, expect, it } from 'vitest';
import { loginTarget, parseRoute } from './router.svelte';

describe('parseRoute', () => {
  it('maps the contract routes', () => {
    expect(parseRoute('/').name).toBe('today');
    expect(parseRoute('/today').name).toBe('today');
    expect(parseRoute('/login').name).toBe('login');
    expect(parseRoute('/journal')).toMatchObject({ name: 'journal', param: null });
    expect(parseRoute('/journal/2026-12-09')).toMatchObject({ name: 'journal', param: '2026-12-09' });
    expect(parseRoute('/pages/01JEXAMPLE')).toMatchObject({ name: 'pages', param: '01JEXAMPLE' });
    expect(parseRoute('/timetable').name).toBe('timetable');
    expect(parseRoute('/board').name).toBe('board');
    expect(parseRoute('/projects')).toMatchObject({ name: 'projects', param: null });
    expect(parseRoute('/projects/my%20app')).toMatchObject({ name: 'projects', param: 'my app' });
    expect(parseRoute('/gantt').name).toBe('gantt');
    expect(parseRoute('/search', '?q=%ED%9A%8C%EC%9D%98').query.get('q')).toBe('회의');
  });
  it('rejects unknown and over-long paths', () => {
    expect(parseRoute('/nope').name).toBe('notfound');
    expect(parseRoute('/gantt/x').name).toBe('notfound');
    expect(parseRoute('/board/x').name).toBe('notfound');
    expect(parseRoute('/journal/2026-12-09/extra').name).toBe('notfound');
  });
  it('decodes parameters and survives bad escapes', () => {
    expect(parseRoute('/pages/%EB%AC%B8%EC%84%9C').param).toBe('문서');
    expect(parseRoute('/pages/%E0%A4%A').param).toBe('%E0%A4%A');
  });
});

describe('loginTarget', () => {
  const target = (qs: string) => loginTarget(new URLSearchParams(qs));
  it('returns to the page that asked for the login', () => {
    expect(target('next=%2Fgantt')).toBe('/gantt');
    expect(target('next=%2Fsearch%3Fq%3D%ED%9A%8C%EC%9D%98')).toBe('/search?q=회의');
  });
  it('falls back to the first screen for a missing, foreign or looping target', () => {
    expect(target('')).toBe('/today');
    expect(target('next=https%3A%2F%2Fevil.example%2F')).toBe('/today');
    expect(target('next=%2F%2Fevil.example')).toBe('/today');
    expect(target('next=%2F%5Cevil.example')).toBe('/today');
    expect(target('next=%2Flogin%3Fnext%3D%2Fgantt')).toBe('/today');
  });
});
