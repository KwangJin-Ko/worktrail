import { mount } from 'svelte';
import './app.css';
import App from './App.svelte';
import { initTheme } from './lib/stores.svelte';

// Settings and unsaved drafts kept under the name used before the rename move to the new one.
try {
  const OLD = 'kjko-workspace.';
  for (const k of Object.keys(localStorage)) {
    if (!k.startsWith(OLD)) continue;
    const to = 'worktrail.' + k.slice(OLD.length);
    if (localStorage.getItem(to) === null) localStorage.setItem(to, localStorage.getItem(k) ?? '');
    localStorage.removeItem(k);
  }
} catch {
  // storage unavailable: nothing to move
}

initTheme();

const target = document.getElementById('app');
if (!target) throw new Error('missing #app');
mount(App, { target });
