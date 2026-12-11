import { mount } from 'svelte';
import './app.css';
import App from './App.svelte';
import { initTheme } from './lib/stores.svelte';

initTheme();

const target = document.getElementById('app');
if (!target) throw new Error('missing #app');
mount(App, { target });
