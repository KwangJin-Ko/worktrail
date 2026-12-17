import { describe, expect, it } from 'vitest';
import { imageWidth, joinImageAlt, splitImageAlt } from './image-size';

describe('image width in the alt text', () => {
  it('reads the width after the last bar', () => {
    expect(splitImageAlt('사진|320')).toEqual({ alt: '사진', width: 320 });
    expect(splitImageAlt('a|b | 48 ')).toEqual({ alt: 'a|b', width: 48 });
    expect(splitImageAlt('|200')).toEqual({ alt: '', width: 200 });
  });

  it('leaves an alt text without a width as it is', () => {
    expect(splitImageAlt('사진')).toEqual({ alt: '사진', width: null });
    expect(splitImageAlt('a|b')).toEqual({ alt: 'a|b', width: null });
    expect(splitImageAlt('버전 |0')).toEqual({ alt: '버전 |0', width: null });
    expect(splitImageAlt(':icon:')).toEqual({ alt: ':icon:', width: null });
  });

  it('writes the width back, kept within limits', () => {
    expect(joinImageAlt('사진', 320.4)).toBe('사진|320');
    expect(joinImageAlt('사진', null)).toBe('사진');
    expect(joinImageAlt('사진', 3)).toBe('사진|24');
    expect(imageWidth(99999)).toBe(4000);
    expect(imageWidth('abc')).toBeNull();
  });
});
