<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Kbd as VitalKbd } from '@mirabelle-labs/vital-ui/components/misc/Kbd';
  import { cn } from '@mirabelle-labs/vital-ui/utils';

  /** Keyboard key cap. Vital's Kbd, reset to Axle's inline, sans, canvas key. */
  let { class: klass = '', children }: { class?: string; children?: Snippet } = $props();

  const cls = $derived(cn('inline font-sans text-muted bg-canvas rounded leading-normal', klass));
</script>

<VitalKbd class={cls}>{@render children?.()}</VitalKbd>
