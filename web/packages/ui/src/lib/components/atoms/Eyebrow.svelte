<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Eyebrow as VitalEyebrow } from '@mirabelle-labs/vital-ui/components/editorial/Eyebrow';

  /** Uppercase accent kicker label. Vital's Eyebrow, sized and tinted by vital-tokens.css. */
  let { class: klass = '', children }: { class?: string; children?: Snippet } = $props();
</script>

<VitalEyebrow size="sm" as="div" class={klass}>{@render children?.()}</VitalEyebrow>
