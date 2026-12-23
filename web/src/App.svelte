<script lang="ts">
  import { APP_NAME } from './lib/brand';
  import { tr } from './lib/i18n';
  import { onMount, type Component } from 'svelte';
  import { setUnauthorizedHandler } from './lib/api';
  import { loginTarget, navigate, router, startRouter, type RouteName } from './lib/router.svelte';
  import { loadSession, palette, session } from './lib/stores.svelte';
  import NavRail from './components/NavRail.svelte';
  import StateBox from './components/StateBox.svelte';
  import Toasts from './components/Toasts.svelte';
  import FilePreview from './components/FilePreview.svelte';
  import AppDownload from './components/AppDownload.svelte';
  import Today from './views/Today.svelte';
  import Login from './views/Login.svelte';

  // Everything except the first screen (today) and login is loaded on demand,
  // so the editor, the Gantt and the calendar never weigh on the first paint.
  const lazyViews: Partial<Record<RouteName, () => Promise<{ default: Component }>>> = {
    journal: () => import('./views/Journal.svelte'),
    pages: () => import('./views/Pages.svelte'),
    projects: () => import('./views/Projects.svelte'),
    board: () => import('./views/Board.svelte'),
    timetable: () => import('./views/Timetable.svelte'),
    gantt: () => import('./views/Gantt.svelte'),
    search: () => import('./views/Search.svelte'),
  };
  const loaded = $state<Partial<Record<RouteName, Component>>>({});
  let chunkError = $state<unknown>(null);
  let Palette = $state<Component | null>(null);

  const route = $derived(router.route);

  function loadView(name: RouteName): void {
    const loader = lazyViews[name];
    if (!loader || loaded[name]) return;
    chunkError = null;
    loader().then(
      (m) => (loaded[name] = m.default),
      (e) => (chunkError = e),
    );
  }

  onMount(() => {
    setUnauthorizedHandler(() => {
      // A request came back 401: the session expired or was never there.
      session.me = null;
      session.status = 'anon';
    });
    void loadSession();
    return startRouter();
  });

  // Route guard: everything but /login needs the session.
  $effect(() => {
    if (session.status === 'anon' && route.name !== 'login') {
      const here = location.pathname + location.search;
      navigate(here === '/' || here === '/today' ? '/login' : `/login?next=${encodeURIComponent(here)}`, { replace: true });
    } else if (session.status === 'authed' && route.name === 'login') {
      navigate(loginTarget(route.query), { replace: true });
    }
  });

  $effect(() => {
    if (session.status === 'authed') loadView(route.name);
  });

  $effect(() => {
    if (palette.open && !Palette) {
      import('./components/SearchPalette.svelte').then(
        (m) => (Palette = m.default),
        () => {
          palette.open = false;
          navigate('/search');
        },
      );
    }
  });

  function onkeydown(e: KeyboardEvent): void {
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'k') {
      if (session.status !== 'authed') return;
      e.preventDefault();
      palette.open = !palette.open;
    }
  }

  // Deep links carry their target in the query; remount the view when it changes.
  const deepKey = $derived(`${route.query.get('task') ?? ''}|${route.query.get('item') ?? ''}|${route.query.get('at') ?? ''}|${route.query.get('date') ?? ''}`);
</script>

<svelte:window {onkeydown} />

{#if session.status === 'loading'}
  <StateBox kind="loading" title={tr('{app} 여는 중…', { app: APP_NAME })} />
{:else if session.status === 'anon' || route.name === 'login'}
  <Login />
{:else}
  <div class="app">
    <NavRail />
    <main>
      {#if route.name === 'today'}
        <Today />
      {:else if route.name === 'notfound'}
        <StateBox kind="empty" title={tr('없는 주소입니다')}>
          <span class="mono">{route.path}</span>
          <a class="btn" href="/today">{tr('오늘 화면으로 가기')}</a>
        </StateBox>
      {:else if loaded[route.name]}
        {@const View = loaded[route.name]}
        {#if route.name === 'timetable' || route.name === 'gantt'}
          {#key deepKey}
            <View />
          {/key}
        {:else}
          <View />
        {/if}
      {:else if chunkError}
        <StateBox kind="error" title={tr('화면을 불러오지 못했습니다')} error={chunkError} onretry={() => loadView(route.name)} />
      {:else}
        <StateBox kind="loading" title={tr('화면 불러오는 중…')} />
      {/if}
    </main>
  </div>
  {#if palette.open && Palette}
    <Palette />
  {/if}
{/if}

<Toasts />
<FilePreview />
<AppDownload />

<style>
  .app {
    display: grid;
    grid-template-columns: var(--rail-w) minmax(0, 1fr);
    height: 100%;
  }
  main {
    min-width: 0;
    min-height: 0;
    overflow: hidden;
  }
  @media (max-width: 860px) {
    .app {
      grid-template-columns: 50px minmax(0, 1fr);
    }
  }
</style>
