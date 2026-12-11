import { describe, expect, it } from 'vitest';
import { hasTitleIcon, titleParts } from './title-icons';

const logo = { name: 'logo', url: '/files/1/logo.png' };
const mark = { name: '우리-회사', url: '/files/2/m.png' };

describe('icons in a title', () => {
  it('cuts the title at the icons it names', () => {
    expect(titleParts(':logo: 주간 회의', [logo])).toEqual([logo, ' 주간 회의']);
    expect(titleParts('가 :logo::우리-회사: 나', [logo, mark])).toEqual(['가 ', logo, mark, ' 나']);
  });
  it('leaves a name that is no icon, and a time, as text', () => {
    expect(titleParts('회의 :없음: 10:30:00', [logo])).toEqual(['회의 :없음: 10:30:00']);
    expect(titleParts(':logo:', [])).toEqual([':logo:']);
    expect(titleParts('', [logo])).toEqual([]);
  });
  it('tells whether a title holds an icon', () => {
    expect(hasTitleIcon('a :logo:', [logo])).toBe(true);
    expect(hasTitleIcon('a :logo', [logo])).toBe(false);
  });
});
