<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Heading } from '@mirabelle-labs/vital-ui/components/typography/Heading';
  import { cn } from '@mirabelle-labs/vital-ui/utils';
  import Eyebrow from '../atoms/Eyebrow.svelte';

  /**
   * Section heading block: eyebrow + h2 + optional lead (children).
   */
  let {
    eyebrow = '',
    title = '',
    class: klass = '',
    children
  }: { eyebrow?: string; title?: string; class?: string; children?: Snippet } = $props();

  // The line height stays after the font size: tailwind-merge drops a `leading-*` that precedes a `text-*` size.
  const headingClass =
    'mt-3 tracking-[-0.02em] text-[clamp(27px,3.6vw,40px)] sm:text-[clamp(27px,3.6vw,40px)] leading-[1.1]';
</script>

<div class={cn('max-w-[700px]', klass)}>
  {#if eyebrow}<Eyebrow>{eyebrow}</Eyebrow>{/if}
  {#if title}
    <Heading level={2} weight="semibold" class={headingClass}>{title}</Heading>
  {/if}
  {#if children}
    <p class="mt-4 text-[16px] leading-relaxed text-muted">{@render children()}</p>
  {/if}
</div>
