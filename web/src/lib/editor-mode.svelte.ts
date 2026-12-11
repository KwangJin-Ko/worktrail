// How Markdown is edited, one preference for every editor in the app (remembered in localStorage).
//   wysiwyg  바로 보기: formatting is applied while typing (Milkdown)
//   source   원문: the Markdown source in CodeMirror
//   plain    기본 입력창: a plain <textarea>, the Hangul IME safety net named in the design (section 9)
export type EditorMode = 'wysiwyg' | 'source' | 'plain';

const KEY = 'kjko-workspace.editor.mode';
const MODES: readonly EditorMode[] = ['wysiwyg', 'source', 'plain'];

function read(): EditorMode {
  try {
    const v = localStorage.getItem(KEY);
    if (v && (MODES as readonly string[]).includes(v)) return v as EditorMode;
  } catch {
    /* storage unavailable */
  }
  return 'wysiwyg';
}

export const editorPrefs = $state<{ mode: EditorMode }>({
  mode: typeof localStorage !== 'undefined' ? read() : 'wysiwyg',
});

export function setEditorMode(mode: EditorMode): void {
  editorPrefs.mode = mode;
  try {
    localStorage.setItem(KEY, mode);
  } catch {
    /* storage unavailable */
  }
}
