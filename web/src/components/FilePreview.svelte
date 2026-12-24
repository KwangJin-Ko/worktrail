<script lang="ts">
  import { tr } from '../lib/i18n';
  // The preview of a file stored on this server: opens when a file chip (or, outside the editor, an
  // image) is clicked anywhere in the app. Images, videos, sound, PDFs and text are shown as they
  // are; an office document is shown as the PDF the server makes of it (when it can).
  import { fileInfo, type FileInfo } from '../lib/file-links';
  import Icon from './Icon.svelte';

  let file = $state<(FileInfo & { url: string }) | null>(null);
  let dialog = $state<HTMLDialogElement>();
  let text = $state<string | null>(null);
  let docUrl = $state<string | null>(null);
  let note = $state('');
  let loading = $state(false);

  function open(href: string): boolean {
    const info = fileInfo(href);
    if (!info) return false;
    file = { ...info, url: href.split(/[?#]/)[0] };
    return true;
  }

  $effect(() => {
    const f = file;
    text = null;
    note = '';
    docUrl = null;
    if (!f) return;
    if (dialog && !dialog.open) dialog.showModal();
    const ctl = new AbortController();
    if (f.kind === 'text') {
      loading = true;
      fetch(f.url, { credentials: 'include', signal: ctl.signal })
        .then((r) => (r.ok ? r.text() : Promise.reject(new Error(String(r.status)))))
        .then((t) => (text = t.length > 400_000 ? `${t.slice(0, 400_000)}\n${tr('… (뒤는 생략했습니다. 내려받아 보세요.)')}` : t))
        .catch(() => !ctl.signal.aborted && (note = tr('내용을 불러오지 못했습니다.')))
        .finally(() => (loading = false));
    } else if (f.kind === 'office') {
      loading = true;
      fetch(`/files/${f.id}/preview`, { credentials: 'include', signal: ctl.signal })
        .then(async (r) => {
          // The frame gets the address itself (the browser has the answer by now): a PDF handed
          // over as a blob is not shown by every browser's PDF viewer.
          if (r.ok) docUrl = `/files/${f.id}/preview`;
          else note = ((await r.json().catch(() => null)) as { message?: string } | null)?.message ?? tr('미리보기를 만들지 못했습니다.');
        })
        .catch(() => !ctl.signal.aborted && (note = tr('미리보기를 불러오지 못했습니다.')))
        .finally(() => (loading = false));
    } else if (f.kind === 'other') {
      note = tr('이 형식은 미리보기가 없습니다. 내려받아 여세요.');
    }
    return () => ctl.abort();
  });

  function onDocClick(e: MouseEvent): void {
    if (e.defaultPrevented || e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
    const target = e.target as Element | null;
    if (!target || dialog?.contains(target)) return;
    const a = target.closest?.<HTMLAnchorElement>('a.file-chip[href], a[href^="/files/"]');
    // In the editor a click on a picture selects it (to move or delete it); a double click opens it.
    const img = target.closest?.<HTMLImageElement>('img[src^="/files/"]:not([alt^=":"])');
    const href = a?.getAttribute('href') ?? (img && (!img.closest('.ws-prose') || e.detail >= 2) ? img.getAttribute('src') : null);
    if (!href || !open(href)) return;
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<svelte:document onclickcapture={onDocClick} />

{#if file}
  <dialog class="dialog preview" bind:this={dialog} onclose={() => (file = null)}>
    <div class="dialog-head">
      <span class="badge">{file.badge}</span>
      <h2 title={file.name}>{file.name}</h2>
      <span class="spacer"></span>
      <a class="btn small" href={`${file.url}?download=1`} download={file.name}><Icon name="down" size={12} />{tr('내려받기')}</a>
      <a class="btn ghost small newtab" href={file.url} target="_blank" rel="noopener">{tr('새 탭')}</a>
      <button class="btn ghost icon" onclick={() => dialog?.close()} aria-label={tr('닫기')}><Icon name="close" /></button>
    </div>
    <div class="body" class:fill={file.kind === 'pdf' || (file.kind === 'office' && docUrl)}>
      {#if file.kind === 'image'}
        <img src={file.url} alt={file.name} />
      {:else if file.kind === 'video'}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video src={file.url} controls autoplay></video>
      {:else if file.kind === 'audio'}
        <audio src={file.url} controls autoplay></audio>
      {:else if file.kind === 'pdf'}
        <iframe src={file.url} title={file.name}></iframe>
      {:else if file.kind === 'office' && docUrl}
        <iframe src={docUrl} title={file.name}></iframe>
      {:else if file.kind === 'text' && text !== null}
        <pre>{text}</pre>
      {:else if loading}
        <p class="note">{file.kind === 'office' ? tr('문서를 미리보기로 바꾸는 중… (처음 한 번은 시간이 걸립니다)') : tr('불러오는 중…')}</p>
      {:else}
        <p class="note">{note}</p>
      {/if}
    </div>
  </dialog>
{/if}

<style>
  /* An app on the home screen has no tabs, and no way back from one. */
  @media (display-mode: standalone) {
    .newtab {
      display: none;
    }
  }
  dialog.preview {
    width: min(1100px, calc(100vw - 32px));
    max-width: none;
    height: min(86vh, 900px);
    display: none;
    flex-direction: column;
    padding: 0;
  }
  dialog.preview[open] {
    display: flex;
  }
  .dialog-head h2 {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: grid;
    place-items: center;
    overflow: auto;
    background: var(--surface-2, var(--surface));
  }
  .body.fill {
    display: block;
    overflow: hidden;
  }
  img,
  video {
    max-width: 100%;
    max-height: 100%;
    object-fit: contain;
  }
  audio {
    width: min(520px, 90%);
  }
  iframe {
    width: 100%;
    height: 100%;
    border: 0;
    background: #fff;
  }
  pre {
    align-self: stretch;
    justify-self: stretch;
    margin: 0;
    padding: 14px 18px;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font-family: var(--font-mono);
    font-size: 12.5px;
    background: var(--bg);
  }
  .note {
    padding: 24px;
    color: var(--text-2);
    text-align: center;
  }
</style>
