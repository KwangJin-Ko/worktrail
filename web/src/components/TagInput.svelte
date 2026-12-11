<script lang="ts">
  // Tag chip input with autocomplete from GET /tags. Shared by every item kind.
  import { loadLookups, lookups } from '../lib/stores.svelte';
  import Icon from './Icon.svelte';
  import { tr } from '../lib/i18n';

  let {
    value,
    onchange,
    placeholder = tr('태그 추가'),
    id = undefined,
    compact = false,
  }: {
    value: string[];
    onchange: (tags: string[]) => void;
    placeholder?: string;
    id?: string;
    compact?: boolean;
  } = $props();

  let text = $state('');
  let open = $state(false);
  let active = $state(-1);
  let inputEl: HTMLInputElement | undefined = $state();
  const listId = `taglist-${Math.random().toString(36).slice(2, 8)}`;

  const suggestions = $derived.by(() => {
    const q = text.trim().toLowerCase();
    return lookups.tags
      .filter((t) => !value.includes(t.name) && (q === '' || t.name.toLowerCase().includes(q)))
      .slice(0, 8);
  });

  function normalize(raw: string): string {
    return raw.normalize('NFC').replace(/^#+/, '').replace(/[,\s]+/g, ' ').trim();
  }

  function add(raw: string): void {
    const name = normalize(raw);
    text = '';
    active = -1;
    open = false;
    if (!name || value.includes(name)) return;
    onchange([...value, name]);
  }

  function remove(name: string): void {
    onchange(value.filter((t) => t !== name));
    inputEl?.focus();
  }

  function onkeydown(e: KeyboardEvent): void {
    // While a Hangul syllable is being composed, Enter/Backspace belong to the IME.
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Enter' || e.key === ',') {
      if (active >= 0 && suggestions[active]) {
        e.preventDefault();
        add(suggestions[active].name);
      } else if (text.trim()) {
        e.preventDefault();
        add(text);
      } else if (e.key === ',') {
        e.preventDefault();
      }
    } else if (e.key === 'Backspace' && text === '' && value.length > 0) {
      e.preventDefault();
      onchange(value.slice(0, -1));
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      open = true;
      active = Math.min(suggestions.length - 1, active + 1);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      active = Math.max(-1, active - 1);
    } else if (e.key === 'Escape' && open) {
      e.stopPropagation();
      open = false;
      active = -1;
    }
  }

  function onfocus(): void {
    open = true;
    void loadLookups();
  }

  function onblur(): void {
    // Commit what was typed so a half-entered tag is not lost.
    if (text.trim()) add(text);
    open = false;
    active = -1;
  }
</script>

<div class="taginput" class:compact>
  {#each value as tag (tag)}
    <span class="chip tag">
      {tag}
      <button type="button" class="x" onclick={() => remove(tag)} aria-label={tr('태그 {tag} 삭제', { tag })}>
        <Icon name="close" size={10} />
      </button>
    </span>
  {/each}
  <input
    {id}
    bind:this={inputEl}
    bind:value={text}
    {placeholder}
    {onkeydown}
    {onfocus}
    {onblur}
    oninput={() => {
      open = true;
      active = -1;
    }}
    role="combobox"
    aria-expanded={open && suggestions.length > 0}
    aria-controls={listId}
    aria-autocomplete="list"
    autocomplete="off"
    spellcheck="false"
  />
  {#if open && suggestions.length > 0}
    <ul class="suggest" id={listId} role="listbox">
      {#each suggestions as s, i (s.id)}
        <li role="option" aria-selected={i === active}>
          <!-- mousedown keeps focus in the input so blur does not close the list first -->
          <button
            type="button"
            tabindex="-1"
            class:active={i === active}
            onmousedown={(e) => {
              e.preventDefault();
              add(s.name);
            }}
          >
            <span>{s.name}</span>
            <span class="faint">{s.count}</span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .taginput {
    position: relative;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    min-height: 30px;
    padding: 4px 6px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--surface);
  }
  .taginput:focus-within {
    outline: 2px solid var(--focus);
    outline-offset: -1px;
  }
  .taginput.compact {
    min-height: 26px;
    padding: 2px 4px;
    border-color: transparent;
    background: transparent;
  }
  .taginput.compact:hover,
  .taginput.compact:focus-within {
    border-color: var(--border-strong);
    background: var(--surface);
  }
  input {
    flex: 1;
    min-width: 72px;
    height: 20px;
    padding: 0 2px;
    border: 0;
    outline: 0;
    background: transparent;
    font-size: 13px;
  }
  input::placeholder {
    color: var(--text-3);
  }
  .x {
    display: inline-grid;
    place-items: center;
    width: 14px;
    height: 14px;
    margin-right: -3px;
    padding: 0;
    border: 0;
    border-radius: 50%;
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }
  .x:hover {
    background: var(--surface-3);
    color: var(--text);
  }
  .suggest {
    position: absolute;
    top: calc(100% + 2px);
    left: 0;
    z-index: 30;
    min-width: 180px;
    max-width: 100%;
    margin: 0;
    padding: 4px;
    list-style: none;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--surface);
    box-shadow: var(--shadow);
  }
  .suggest button {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    width: 100%;
    padding: 3px 8px;
    border: 0;
    border-radius: 3px;
    background: transparent;
    font-size: 13px;
    text-align: left;
    cursor: pointer;
  }
  .suggest button:hover,
  .suggest button.active {
    background: var(--accent-soft);
    color: var(--accent-soft-text);
  }
</style>
