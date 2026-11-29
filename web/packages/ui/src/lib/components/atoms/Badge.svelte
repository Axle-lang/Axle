<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Badge as VitalBadge } from '@mirabelle-labs/vital-ui/components/badge/Badge';
  import { cn } from '@mirabelle-labs/vital-ui/utils';

  /** Pill badge, e.g. version tag. Vital's neutral subtle badge, bordered and at Axle's size. */
  let { class: klass = '', children }: { class?: string; children?: Snippet } = $props();

  /*
   * Axle's badge classes always won over a caller's conflicting class (the
   * stylesheet order put them later), so the caller's class goes first here
   * and the badge's own values follow it.
   */
  const cls = $derived(
    cn(klass, 'border border-line h-auto px-2 py-0.5 text-[11px] leading-normal text-muted')
  );
</script>

<VitalBadge color="neutral" variant="subtle" size="md" class={cls}>
  {@render children?.()}
</VitalBadge>
