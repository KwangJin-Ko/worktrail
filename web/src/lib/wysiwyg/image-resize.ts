// A stored picture in the editor can be sized: once it is selected, a handle at each bottom corner
// changes its width by dragging (the height follows, so the shape stays), and a double click on a
// handle gives it back its own size. The width is a node attribute, written into the Markdown as
// ![name|width](…) (see lib/image-size.ts).
import { Plugin, PluginKey, NodeSelection } from '@milkdown/kit/prose/state';
import type { Node as ProseNode } from '@milkdown/kit/prose/model';
import type { EditorView, NodeView } from '@milkdown/kit/prose/view';
import { imageWidth, MIN_IMAGE_WIDTH } from '../image-size';
import { tr } from '../i18n';

/** Only pictures stored here are shown (and sized); an icon (alt ":name:") keeps the height of a line. */
export function isSizable(node: ProseNode): boolean {
  const src = String(node.attrs.src ?? '');
  const alt = String(node.attrs.alt ?? '');
  return /^\/(?!\/)/.test(src) && !/^:.+:$/.test(alt);
}

class ImageView implements NodeView {
  dom: HTMLElement;
  private img: HTMLImageElement;
  private dragging = false;

  constructor(
    private node: ProseNode,
    private view: EditorView,
    private getPos: () => number | undefined,
  ) {
    this.dom = document.createElement('span');
    this.dom.className = 'ws-img';
    this.img = document.createElement('img');
    this.dom.append(this.img);
    for (const side of ['left', 'right'] as const) {
      const handle = document.createElement('span');
      handle.className = `ws-img-handle ${side}`;
      handle.title = tr('끌어서 크기 조절, 두 번 누르면 원래 크기');
      handle.draggable = false;
      handle.addEventListener('pointerdown', (e) => this.startDrag(e, side));
      handle.addEventListener('dblclick', (e) => {
        e.preventDefault();
        e.stopPropagation();
        this.commit(null);
      });
      this.dom.append(handle);
    }
    this.render();
  }

  private render(): void {
    const { src, alt, title } = this.node.attrs as Record<string, string>;
    this.img.setAttribute('src', src);
    this.img.setAttribute('alt', alt ?? '');
    if (title) this.img.setAttribute('title', title);
    else this.img.removeAttribute('title');
    const width = imageWidth(this.node.attrs.width);
    this.img.style.width = width ? `${width}px` : '';
  }

  private startDrag(e: PointerEvent, side: 'left' | 'right'): void {
    if (e.button !== 0 || !this.view.editable) return;
    e.preventDefault();
    e.stopPropagation();
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    this.dragging = true;
    this.dom.classList.add('resizing');
    const startX = e.clientX;
    const startWidth = this.img.getBoundingClientRect().width;
    const most = Math.max(MIN_IMAGE_WIDTH, this.view.dom.clientWidth);
    let width = startWidth;
    const move = (ev: PointerEvent): void => {
      const dx = (ev.clientX - startX) * (side === 'left' ? -1 : 1);
      width = Math.min(most, Math.max(MIN_IMAGE_WIDTH, startWidth + dx));
      this.img.style.width = `${Math.round(width)}px`;
    };
    const end = (ev: PointerEvent): void => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', end);
      handle.removeEventListener('pointercancel', end);
      if (handle.hasPointerCapture(ev.pointerId)) handle.releasePointerCapture(ev.pointerId);
      this.dragging = false;
      this.dom.classList.remove('resizing');
      if (ev.type === 'pointercancel' || Math.abs(width - startWidth) < 1) this.render();
      else this.commit(width);
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', end);
    handle.addEventListener('pointercancel', end);
  }

  private commit(width: number | null): void {
    const pos = this.getPos();
    if (pos === undefined) return;
    const w = width === null ? null : imageWidth(width);
    if (w === (imageWidth(this.node.attrs.width) ?? null)) return this.render();
    const tx = this.view.state.tr.setNodeMarkup(pos, undefined, { ...this.node.attrs, width: w });
    tx.setSelection(NodeSelection.create(tx.doc, pos));
    this.view.dispatch(tx);
    this.view.focus();
  }

  update(node: ProseNode): boolean {
    if (node.type !== this.node.type || !isSizable(node)) return false;
    this.node = node;
    if (!this.dragging) this.render();
    return true;
  }

  selectNode(): void {
    this.dom.classList.add('ProseMirror-selectednode');
  }

  deselectNode(): void {
    this.dom.classList.remove('ProseMirror-selectednode');
  }

  stopEvent(e: Event): boolean {
    return (e.target as Element | null)?.classList?.contains('ws-img-handle') === true;
  }

  ignoreMutation(): boolean {
    return true;
  }
}

/** The node view for pictures; anything else drawn by the schema's own toDOM. */
export function imageResizePlugin(): Plugin {
  return new Plugin({
    key: new PluginKey('ws-image-resize'),
    props: {
      nodeViews: {
        image: (node, view, getPos) => (isSizable(node) ? new ImageView(node, view, getPos) : (undefined as unknown as NodeView)),
      },
    },
  });
}
