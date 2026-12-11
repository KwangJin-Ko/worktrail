// How links are shown: a file stored on this server (/files/<id>/<name>) as a chip with its type,
// and an outside address by its service and the name of the thing instead of the whole URL.
// Pure functions; the read-only renderer and the editor both use them.

import { isKorean, tr } from './i18n';

export type FileKind = 'image' | 'video' | 'audio' | 'pdf' | 'text' | 'office' | 'other';
export interface FileInfo {
  id: string;
  name: string;
  ext: string;
  kind: FileKind;
  /** Short type word on the chip. */
  badge: string;
}

const IMAGE = tr('이미지');
const VIDEO = tr('영상');
const AUDIO = tr('소리');
// One document, as opposed to the "문서" section ("Documents").
const ONE_DOC = isKorean ? '문서' : 'Document';
const KIND_BY_EXT: Record<string, [FileKind, string]> = {
  png: ['image', IMAGE], jpg: ['image', IMAGE], jpeg: ['image', IMAGE], gif: ['image', IMAGE], webp: ['image', IMAGE],
  avif: ['image', IMAGE], bmp: ['image', IMAGE],
  mp4: ['video', VIDEO], m4v: ['video', VIDEO], webm: ['video', VIDEO], mov: ['video', VIDEO], mkv: ['video', VIDEO],
  mp3: ['audio', AUDIO], m4a: ['audio', AUDIO], wav: ['audio', AUDIO], ogg: ['audio', AUDIO],
  pdf: ['pdf', 'PDF'],
  txt: ['text', 'TXT'], md: ['text', 'MD'], log: ['text', 'LOG'], csv: ['text', 'CSV'], json: ['text', 'JSON'], yaml: ['text', 'YAML'],
  yml: ['text', 'YAML'], toml: ['text', 'TOML'], ini: ['text', 'INI'], conf: ['text', 'CONF'],
  doc: ['office', 'DOC'], docx: ['office', 'DOC'], odt: ['office', 'DOC'], rtf: ['office', 'DOC'],
  ppt: ['office', 'PPT'], pptx: ['office', 'PPT'], odp: ['office', 'PPT'],
  xls: ['office', 'XLS'], xlsx: ['office', 'XLS'], ods: ['office', 'XLS'],
  hwp: ['office', 'HWP'], hwpx: ['office', 'HWP'],
};

export function extOf(name: string): string {
  const m = /\.([A-Za-z0-9]{1,10})$/.exec(name);
  return m ? m[1].toLowerCase() : '';
}
export function kindOfName(name: string): { kind: FileKind; badge: string } {
  const ext = extOf(name);
  const hit = KIND_BY_EXT[ext];
  return hit ? { kind: hit[0], badge: hit[1] } : { kind: 'other', badge: ext ? ext.toUpperCase().slice(0, 5) : tr('파일') };
}

function decode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** A file stored on this server, from its address; null for anything else. */
export function fileInfo(href: string | null | undefined): FileInfo | null {
  const m = /^\/files\/([0-9A-Za-z]{26})\/([^/?#]+)(?:[?#].*)?$/.exec((href ?? '').trim());
  if (!m) return null;
  const name = decode(m[2]);
  return { id: m[1], name, ext: extOf(name), ...kindOfName(name) };
}

export interface ShortLink {
  /** Service word shown in front ("Drive", "YouTube", or the host). */
  service: string;
  /** What is linked, as far as the address tells. */
  label: string;
}

const trimHost = (h: string) => h.replace(/^www\./, '');
const clip = (s: string, n = 48) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);

/** A short way to show an outside address. Null when it is not an http(s) address. */
export function shortLink(href: string): ShortLink | null {
  let u: URL;
  try {
    u = new URL(href.trim());
  } catch {
    return null;
  }
  if (u.protocol !== 'http:' && u.protocol !== 'https:') return null;
  const host = trimHost(u.hostname);
  const parts = u.pathname.split('/').filter(Boolean).map(decode);
  const last = parts[parts.length - 1] ?? '';

  if (host === 'drive.google.com') {
    if (parts[0] === 'drive' && parts.includes('folders')) return { service: 'Drive', label: tr('폴더') };
    if (parts[0] === 'file') return { service: 'Drive', label: tr('파일') };
    return { service: 'Drive', label: parts[0] === 'drive' ? tr('내 드라이브') : tr('파일') };
  }
  if (host === 'docs.google.com') {
    const kind: Record<string, string> = { document: ONE_DOC, spreadsheets: tr('시트'), presentation: tr('슬라이드'), forms: tr('설문') };
    return { service: 'Google', label: kind[parts[0]] ?? ONE_DOC };
  }
  if (host === 'youtube.com' || host === 'youtu.be' || host === 'm.youtube.com') return { service: 'YouTube', label: VIDEO };
  if (host === 'github.com') {
    if (parts.length >= 4 && (parts[2] === 'issues' || parts[2] === 'pull')) return { service: 'GitHub', label: `${parts[0]}/${parts[1]} #${parts[3]}` };
    if (parts.length >= 5 && (parts[2] === 'blob' || parts[2] === 'tree')) return { service: 'GitHub', label: clip(`${parts[1]} / ${parts.slice(4).join('/')}`) };
    if (parts.length >= 2) return { service: 'GitHub', label: `${parts[0]}/${parts[1]}` };
    return { service: 'GitHub', label: parts[0] ?? '' };
  }
  if (host.endsWith('notion.so') || host.endsWith('notion.site')) {
    // "제목-32자리id" → the title words.
    const title = last.replace(/-?[0-9a-f]{32}$/i, '').replace(/-/g, ' ').trim();
    return { service: 'Notion', label: clip(title || tr('페이지')) };
  }
  if (host === 'figma.com') return { service: 'Figma', label: clip((parts[2] ?? tr('파일')).replace(/-/g, ' ')) };
  if (host.endsWith('slack.com')) return { service: 'Slack', label: tr('메시지') };
  if (host.endsWith('sharepoint.com') || host === 'onedrive.live.com' || host === '1drv.ms') return { service: 'OneDrive', label: clip(last || tr('파일')) };
  if (host === 'dropbox.com') return { service: 'Dropbox', label: clip(last || tr('파일')) };
  // Anything else: the host, and the last readable part of the path (a file or page name).
  const readable = [...parts].reverse().find((p) => /[\p{L}]/u.test(p) && p.length <= 80) ?? '';
  return { service: host, label: clip(readable) };
}

/**
 * The words a bare address is replaced by: what is linked ("폴더", "rust-lang/rust #123"), or the
 * service alone when the address says nothing more. The service itself is shown as a small tag in
 * front of the link (see linkDecor), so it is not repeated here.
 */
export function shortLinkText(href: string): string | null {
  const s = shortLink(href);
  if (!s) return null;
  return s.label || s.service;
}

/** "3.2 MB" */
export function fmtBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(n < 10 * 1024 ? 1 : 0)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(n < 10 * 1024 * 1024 ? 1 : 0)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(1)} GB`;
}

/** Class and data attributes a link element gets. */
export function linkDecor(href: string | null | undefined): Record<string, string> {
  const file = fileInfo(href);
  if (file) return { class: 'file-chip', 'data-kind': file.kind, 'data-badge': file.badge };
  const short = href ? shortLink(href) : null;
  if (short) return short.label ? { class: 'ext-link', 'data-service': short.service } : { class: 'ext-link' };
  return {};
}
