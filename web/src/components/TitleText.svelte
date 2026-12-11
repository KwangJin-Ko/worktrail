<script lang="ts">
  // A title, with each ":name:" of the owner's icons drawn as its picture.
  import { ownIcons } from '../lib/icons.svelte';
  import { titleParts } from '../lib/title-icons';

  let { text }: { text: string } = $props();
  const parts = $derived(titleParts(text, ownIcons()));
</script>

{#each parts as p, i (i)}{#if typeof p === 'string'}{p}{:else}<img class="title-icon" src={p.url} alt={`:${p.name}:`} draggable="false" />{/if}{/each}

<style>
  .title-icon {
    display: inline-block;
    height: 1.15em;
    width: auto;
    max-width: 7em;
    margin: 0 0.1em;
    border-radius: 2px;
    vertical-align: -0.2em;
    object-fit: contain;
  }
</style>
