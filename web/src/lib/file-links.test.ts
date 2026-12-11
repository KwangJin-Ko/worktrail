import { describe, expect, it } from 'vitest';
import { fileInfo, fmtBytes, linkDecor, shortLink, shortLinkText } from './file-links';

describe('stored files', () => {
  it('reads the name and the kind from the address', () => {
    const f = fileInfo('/files/01M9FJNRGETCHRPWPWVRCRCW8K/%EB%B0%9C%ED%91%9C%20%EC%9E%90%EB%A3%8C.pptx')!;
    expect(f).toMatchObject({ name: '발표 자료.pptx', ext: 'pptx', kind: 'office', badge: 'PPT' });
    expect(fileInfo('/files/01M9FJNRGETCHRPWPWVRCRCW8K/a.MP4')!.kind).toBe('video');
    expect(fileInfo('/files/01M9FJNRGETCHRPWPWVRCRCW8K/a.hwp')!.badge).toBe('HWP');
    expect(fileInfo('/files/01M9FJNRGETCHRPWPWVRCRCW8K/a.zip')).toMatchObject({ kind: 'other', badge: 'ZIP' });
    expect(fileInfo('/pages/x')).toBeNull();
    expect(fileInfo('https://example.com/files/01M9FJNRGETCHRPWPWVRCRCW8K/a.png')).toBeNull();
  });
  it('decorates links', () => {
    expect(linkDecor('/files/01M9FJNRGETCHRPWPWVRCRCW8K/a.pdf')).toEqual({ class: 'file-chip', 'data-kind': 'pdf', 'data-badge': 'PDF' });
    expect(linkDecor('https://drive.google.com/drive/folders/abc')).toEqual({ class: 'ext-link', 'data-service': 'Drive' });
    expect(linkDecor('/pages/x')).toEqual({});
    expect(linkDecor('https://example.com/')).toEqual({ class: 'ext-link' });
  });
  it('formats sizes', () => {
    expect(fmtBytes(900)).toBe('900 B');
    expect(fmtBytes(3_400_000)).toBe('3.2 MB');
  });
});

describe('outside addresses', () => {
  it('names the service and the thing', () => {
    expect(shortLinkText('https://drive.google.com/drive/folders/1AbCdEf?usp=sharing')).toBe('폴더');
    expect(shortLinkText('https://drive.google.com/file/d/1AbCdEf/view')).toBe('파일');
    expect(shortLinkText('https://docs.google.com/spreadsheets/d/1AbC/edit#gid=0')).toBe('시트');
    expect(shortLinkText('https://docs.google.com/presentation/d/1AbC/edit')).toBe('슬라이드');
    expect(shortLinkText('https://github.com/rust-lang/rust/pull/123')).toBe('rust-lang/rust #123');
    expect(shortLinkText('https://www.notion.so/team/Weekly-Notes-0123456789abcdef0123456789abcdef')).toBe('Weekly Notes');
    expect(shortLinkText('https://example.com/docs/guide/%EC%84%A4%EC%B9%98.html?x=1')).toBe('설치.html');
    expect(shortLinkText('https://example.com/')).toBe('example.com');
    expect(shortLink('mailto:a@b.c')).toBeNull();
    expect(shortLink('not a url')).toBeNull();
  });
});
