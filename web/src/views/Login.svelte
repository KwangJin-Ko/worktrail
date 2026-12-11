<script lang="ts">
  import { APP_NAME } from '../lib/brand';
  // 로그인: the single owner account. Accounts are created on the server with `kjko-workspace set-password`.
  import { ApiError, api, errorText } from '../lib/api';
  import { loginTarget, navigate, router } from '../lib/router.svelte';
  import { loadSession } from '../lib/stores.svelte';

  let username = $state('');
  let password = $state('');
  let busy = $state(false);
  let error = $state('');
  let passwordEl = $state<HTMLInputElement>();

  $effect(() => {
    document.title = `로그인 · ${APP_NAME}`;
  });

  async function submit(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (busy) return;
    busy = true;
    error = '';
    try {
      // Read the target first: once the session is there the app shell leaves /login on its own.
      const target = loginTarget(router.route.query);
      await api.login(username.trim(), password);
      await loadSession();
      navigate(target, { replace: true });
    } catch (err) {
      error = err instanceof ApiError && err.status === 401 ? '아이디 또는 비밀번호가 맞지 않습니다.' : errorText(err);
      password = '';
      // The field was emptied, so that is where typing continues.
      passwordEl?.focus();
    } finally {
      busy = false;
    }
  }
</script>

<main class="login">
  <form onsubmit={submit}>
    <div class="brand">
      <span class="word">{APP_NAME}</span>
      <span class="sub">업무 일지</span>
    </div>
    <label class="field">
      <span class="label">아이디</span>
      <!-- svelte-ignore a11y_autofocus -->
      <input class="input" bind:value={username} autocomplete="username" autocapitalize="none" spellcheck="false" required autofocus />
    </label>
    <label class="field">
      <span class="label">비밀번호</span>
      <input class="input" type="password" bind:value={password} bind:this={passwordEl} autocomplete="current-password" required />
    </label>
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <button class="btn primary" type="submit" disabled={busy}>{busy ? '확인 중…' : '로그인'}</button>
    <p class="hint">계정은 서버에서 <code>kjko-workspace set-password</code> 로 만듭니다.</p>
  </form>
</main>

<style>
  .login {
    display: grid;
    place-items: start center;
    height: 100%;
    padding: 14vh 16px 0;
  }
  form {
    display: grid;
    gap: 12px;
    width: min(320px, 100%);
    padding: 22px 22px 18px;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .brand {
    display: flex;
    align-items: baseline;
    gap: 8px;
    margin-bottom: 4px;
  }
  .word {
    font-size: 22px;
    font-weight: 800;
    letter-spacing: -0.03em;
  }
  .sub {
    font-size: 12.5px;
    color: var(--text-3);
  }
  .btn {
    justify-content: center;
    height: 34px;
  }
  .err {
    padding: 6px 10px;
    border-radius: var(--radius-sm);
    background: var(--fail-soft);
    color: var(--fail);
    font-size: 12.5px;
  }
  .hint {
    font-size: 12px;
    color: var(--text-3);
  }
</style>
