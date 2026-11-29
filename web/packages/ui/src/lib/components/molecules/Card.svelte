<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Card as VitalCard } from '@mirabelle-labs/vital-ui/components/surface/Card';
  import { cn } from '@mirabelle-labs/vital-ui/utils';

  /**
   * Bordered, rounded container. `tone` picks the surface: `canvas` is an
   * outlined card on the page, `surface` a filled one. Vital's Card, with
   * the clip and text-align defaults turned off to match Axle's card.
   */
  let {
    tone = 'canvas',
    class: klass = '',
    children
  }: { tone?: 'canvas' | 'surface'; class?: string; children?: Snippet } = $props();

  /* `!text-align` keeps the inherited alignment: vital's `text-start` would pin it to the start edge. */
  const CANVAS = 'bg-canvas';
  const SHARED = 'overflow-visible ![text-align:inherit]';
  const cls = $derived(cn(tone === 'surface' ? '' : CANVAS, SHARED, klass));
</script>

<VitalCard variant={tone === 'surface' ? 'default' : 'outline'} class={cls}>
  {@render children?.()}
</VitalCard>
