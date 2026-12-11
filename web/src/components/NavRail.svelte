<script lang="ts">
  import { APP_NAME } from '../lib/brand';
  // Left navigation rail. Collapses to icons on narrow windows.
  import { api } from '../lib/api';
  import { navigate, router, type RouteName } from '../lib/router.svelte';
  import { palette, session, setTheme, theme, type ThemeChoice } from '../lib/stores.svelte';
  import Icon, { type IconName } from './Icon.svelte';

  const items: { name: RouteName; href: string; label: string; icon: IconName }[] = [
    { name: 'journal', href: '/journal', label: '일지', icon: 'journal' },
    { name: 'projects', href: '/projects', label: '프로젝트', icon: 'folder' },
    { name: 'pages', href: '/pages', label: '문서', icon: 'pages' },
    { name: 'board', href: '/board', label: '보드', icon: 'board' },
    { name: 'timetable', href: '/timetable', label: '타임테이블', icon: 'timetable' },
    { name: 'gantt', href: '/gantt', label: '간트', icon: 'gantt' },
    { name: 'search', href: '/search', label: '검색', icon: 'search' },
  ];

  const THEMES: { value: ThemeChoice; label: string; icon: IconName }[] = [
    { value: 'system', label: '시스템 설정 따름', icon: 'system' },
    { value: 'light', label: '밝게', icon: 'sun' },
    { value: 'dark', label: '어둡게', icon: 'moon' },
  ];

  const isMac = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform);

  async function logout(): Promise<void> {
    try {
      await api.logout();
    } catch {
      /* the cookie may already be gone */
    }
    session.me = null;
    session.status = 'anon';
    navigate('/login');
  }
</script>

<nav class="rail" aria-label="주 메뉴">
  <a class="brand" href="/journal" aria-label={`${APP_NAME} 일지로`}>
    <span class="word">{APP_NAME}</span>
  </a>

  <button class="find" onclick={() => (palette.open = true)} title="어디서나 검색">
    <Icon name="search" size={14} />
    <span class="txt">빠른 검색</span>
    <span class="keys"><kbd>{isMac ? '⌘' : 'Ctrl'}</kbd><kbd>K</kbd></span>
  </button>

  <ul>
    {#each items as it (it.name)}
      <li>
        <a href={it.href} class:active={router.route.name === it.name} aria-current={router.route.name === it.name ? 'page' : undefined} title={it.label}>
          <Icon name={it.icon} />
          <span class="txt">{it.label}</span>
        </a>
      </li>
    {/each}
  </ul>

  <span class="spacer"></span>

  <div class="themes" role="group" aria-label="화면 테마">
    {#each THEMES as t (t.value)}
      <button aria-pressed={theme.choice === t.value} onclick={() => setTheme(t.value)} title={`테마: ${t.label}`} aria-label={`테마: ${t.label}`}>
        <Icon name={t.icon} size={14} />
      </button>
    {/each}
  </div>

  <div class="user">
    <span class="txt name" title={session.me ? `시간대 ${session.me.tz}` : ''}>{session.me?.username ?? ''}</span>
    <button class="btn ghost icon small" onclick={logout} title="로그아웃" aria-label="로그아웃"><Icon name="logout" size={14} /></button>
  </div>
</nav>

<style>
  .rail {
    display: flex;
    flex-direction: column;
    gap: 8px;
    height: 100%;
    padding: 12px 8px 10px;
    border-right: 1px solid var(--border);
    background: var(--surface-2);
    overflow: hidden auto;
  }
  .brand {
    display: flex;
    align-items: baseline;
    padding: 0 8px 4px;
    color: var(--text);
    text-decoration: none;
  }
  .word {
    font-size: 15px;
    font-weight: 800;
    letter-spacing: -0.03em;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .find {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 8px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface);
    color: var(--text-3);
    font-size: 12.5px;
    cursor: pointer;
  }
  .find:hover {
    border-color: var(--border-strong);
    color: var(--text-2);
  }
  .find .txt {
    flex: 1;
    text-align: left;
  }
  .keys {
    display: inline-flex;
    gap: 2px;
  }
  ul {
    display: grid;
    gap: 1px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li a {
    display: flex;
    align-items: center;
    gap: 9px;
    height: 32px;
    padding: 0 8px;
    border-radius: var(--radius-sm);
    color: var(--text-2);
    font-size: 13.5px;
    text-decoration: none;
  }
  li a:hover {
    background: var(--surface-3);
    color: var(--text);
  }
  li a.active {
    background: var(--surface);
    color: var(--text);
    font-weight: 700;
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .spacer {
    flex: 1;
  }
  .themes {
    display: flex;
    align-self: flex-start;
    margin-left: 4px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    overflow: hidden;
  }
  .themes button {
    display: grid;
    place-items: center;
    width: 28px;
    height: 24px;
    border: 0;
    border-left: 1px solid var(--border);
    background: transparent;
    color: var(--text-3);
    cursor: pointer;
  }
  .themes button:first-child {
    border-left: 0;
  }
  .themes button:hover {
    color: var(--text);
  }
  .themes button[aria-pressed="true"] {
    background: var(--surface);
    color: var(--accent);
  }
  .user {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 2px 0 8px;
    font-size: 12.5px;
    color: var(--text-2);
  }
  .name {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  @media (max-width: 860px) {
    .rail {
      padding: 10px 6px;
      align-items: center;
    }
    .txt,
    .keys,
    .word {
      display: none;
    }
    .brand::before {
      content: "k";
      font-size: 18px;
      font-weight: 800;
    }
    .brand {
      padding: 0 0 4px;
    }
    .find,
    li a {
      width: 36px;
      padding: 0;
      justify-content: center;
    }
    .themes {
      flex-direction: column;
      margin-left: 0;
      align-self: center;
    }
    .themes button {
      border-left: 0;
      border-top: 1px solid var(--border);
    }
    .themes button:first-child {
      border-top: 0;
    }
    .user {
      padding: 0;
    }
  }
</style>
