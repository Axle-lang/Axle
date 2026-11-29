<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Heading } from '@mirabelle-labs/vital-ui/components/typography/Heading';

  /**
   * Doc page title block: optional breadcrumb + h1 + lead paragraph.
   */
  let {
    crumb = '',
    leaf = '',
    title,
    children
  }: { crumb?: string; leaf?: string; title: string; children?: Snippet } = $props();
</script>

{#if crumb}
  <div class="text-[13px] text-muted flex items-center gap-2">
    {crumb} <span class="text-line">/</span> <span class="text-fg">{leaf}</span>
  </div>
{/if}
<Heading
  level={1}
  weight="semibold"
  class="mt-3 text-[34px] sm:text-[34px] leading-tight tracking-[-0.02em]">{title}</Heading
>
{#if children}
  <p class="mt-4 text-[17px] leading-[1.65] text-muted">{@render children()}</p>
{/if}
