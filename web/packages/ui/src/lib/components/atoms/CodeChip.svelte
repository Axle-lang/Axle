<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Code } from '@mirabelle-labs/vital-ui/components/typography/Code';
  import { cn } from '@mirabelle-labs/vital-ui/utils';

  /** Inline monospace code chip. Vital's inline code, with Axle's surface, size and padding. */
  let { class: klass = '', children }: { class?: string; children?: Snippet } = $props();

  const cls = $derived(cn('rounded-md px-2 py-1 text-[12px] bg-surface text-muted', klass));
</script>

<Code variant="inline" class={cls}>{@render children?.()}</Code>
