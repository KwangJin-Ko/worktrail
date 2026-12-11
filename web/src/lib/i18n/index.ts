// Two interface languages: Korean (the source text) and English.
//
// Text is written in Korean where it is used and wrapped in `tr()`:
//
//   tr('저장')                       -> 'Save' in English
//   tr('{n}개 항목', { n: 3 })       -> '3 items'
//
// The English text lives in the `en-*.ts` files next to this one, keyed by the Korean source.
// A missing entry shows the Korean text. The language is fixed for the life of the page:
// switching it reloads the page, so text may be read once, at module level too.
import areaDocs from './en-docs';
import areaEntries from './en-entries';
import areaPlanning from './en-planning';
import areaShell from './en-shell';

export type Lang = 'ko' | 'en';
const LANG_KEY = 'worktrail.lang';

function readLang(): Lang {
  // Tests check the Korean source text.
  if (import.meta.env?.MODE === 'test') return 'ko';
  try {
    const v = localStorage.getItem(LANG_KEY);
    if (v === 'ko' || v === 'en') return v;
  } catch {
    /* storage unavailable */
  }
  const wanted = typeof navigator !== 'undefined' ? navigator.language : 'ko';
  return /^ko\b/i.test(wanted) ? 'ko' : 'en';
}

export const lang: Lang = readLang();
export const isKorean = lang === 'ko';
/** For `Intl` formatters and `toLocaleString`. */
export const locale = isKorean ? 'ko-KR' : 'en-US';

const EN: Record<string, string> = { ...areaShell, ...areaDocs, ...areaEntries, ...areaPlanning };

/** The text in the chosen language. `{name}` parts are filled from `vars`. */
export function tr(ko: string, vars?: Record<string, string | number>): string {
  let text = isKorean ? ko : (EN[ko] ?? ko);
  if (vars) for (const k of Object.keys(vars)) text = text.replaceAll(`{${k}}`, String(vars[k]));
  return text;
}

export function setLang(next: Lang): void {
  if (next === lang) return;
  try {
    localStorage.setItem(LANG_KEY, next);
  } catch {
    return; // cannot be remembered, so a reload would not change anything
  }
  location.reload();
}

if (typeof document !== 'undefined') document.documentElement.lang = lang;

/** Every English entry (for the check that no text was left without one). */
export const englishEntries: Readonly<Record<string, string>> = EN;
