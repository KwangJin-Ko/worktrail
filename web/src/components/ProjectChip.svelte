<script lang="ts">
  // A project name that leads to the project's page. `nested` is for places where the chip sits inside
  // another control (a card's header button, a result row link): there it cannot be a link element,
  // so it takes the click itself.
  import { projectHref, projectLabel } from '../lib/projects';
  import { navigate } from '../lib/router.svelte';
  import { tr } from '../lib/i18n';

  let { name, nested = false }: { name: string; nested?: boolean } = $props();

  function go(node: HTMLElement): { destroy: () => void } {
    // A direct listener (not a delegated one), so it runs before the control around it.
    const onClick = (e: MouseEvent) => {
      if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
      e.preventDefault();
      e.stopPropagation();
      navigate(projectHref(name));
    };
    node.addEventListener('click', onClick);
    return { destroy: () => node.removeEventListener('click', onClick) };
  }
</script>

{#if nested}
  <span class="chip project plink" role="link" tabindex="-1" title={tr('{name} 프로젝트 보기', { name: projectLabel(name) })} use:go>{projectLabel(name)}</span>
{:else}
  <a class="chip project plink" href={projectHref(name)} title={tr('{name} 프로젝트 보기', { name: projectLabel(name) })} draggable="false">{projectLabel(name)}</a>
{/if}

<style>
  .plink {
    text-decoration: none;
    cursor: pointer;
  }
  .plink:hover {
    box-shadow: inset 0 0 0 1px var(--accent);
  }
</style>
