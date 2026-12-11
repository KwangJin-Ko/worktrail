import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { englishEntries, tr } from './index';

const SRC = join(__dirname, '..', '..');

function sources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = join(dir, e.name);
    if (e.isDirectory()) return sources(p);
    if (!/\.(svelte|ts)$/.test(e.name) || /\.test\.ts$/.test(e.name) || p.includes(join('lib', 'i18n'))) return [];
    return [p];
  });
}

/** Every literal first argument of a `tr(...)` call, with where it is. */
function keys(): { key: string; file: string }[] {
  const out: { key: string; file: string }[] = [];
  const call = /\btr\(\s*(?:'((?:[^'\\]|\\.)*)'|"((?:[^"\\]|\\.)*)"|`((?:[^`\\$]|\\.)*)`)/g;
  for (const file of sources(SRC)) {
    const text = readFileSync(file, 'utf8');
    for (const m of text.matchAll(call)) {
      const raw = m[1] ?? m[2] ?? m[3] ?? '';
      out.push({ key: raw.replace(/\\(['"`\\])/g, '$1').replace(/\\n/g, '\n'), file: file.slice(SRC.length + 1) });
    }
  }
  return out;
}

const names = (s: string): string[] => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();

describe('English text', () => {
  const used = keys();

  it('finds the calls', () => {
    expect(used.length).toBeGreaterThan(300);
  });

  it('exists for every Korean text the screens use', () => {
    const missing = used.filter((u) => /[가-힣]/.test(u.key) && !(u.key in englishEntries)).map((u) => `${u.file}: ${u.key}`);
    expect([...new Set(missing)]).toEqual([]);
  });

  it('fills the same {names} as the Korean text', () => {
    const wrong = used
      .filter((u) => u.key in englishEntries && names(u.key).join() !== names(englishEntries[u.key]).join())
      .map((u) => `${u.file}: ${u.key} -> ${englishEntries[u.key]}`);
    expect([...new Set(wrong)]).toEqual([]);
  });

  it('has no Korean left in it', () => {
    const korean = Object.entries(englishEntries).filter(([, en]) => /[가-힣]/.test(en)).map(([ko, en]) => `${ko} -> ${en}`);
    expect(korean).toEqual([]);
  });

  it('is never looked up with a value that is not written out', () => {
    const dynamic: string[] = [];
    for (const file of sources(SRC)) {
      const text = readFileSync(file, 'utf8');
      for (const m of text.matchAll(/\btr\(\s*([^'"`\s)])/g)) dynamic.push(`${file.slice(SRC.length + 1)}: tr(${m[1]}…`);
    }
    expect(dynamic).toEqual([]);
  });
});

describe('tr', () => {
  it('fills names and keeps the Korean text in tests', () => {
    expect(tr('{n}개 항목', { n: 3 })).toBe('3개 항목');
  });
});
