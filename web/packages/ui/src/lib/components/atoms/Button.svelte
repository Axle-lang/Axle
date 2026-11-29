<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Button as VitalButton } from '@mirabelle-labs/vital-ui/components/button/Button';
  import { cn } from '@mirabelle-labs/vital-ui/utils';

  /**
   * Button / link. Renders <a> when `href` is set, otherwise <button type="button">.
   * Vital's Button; the classes below carry Axle's hover, padding and border
   * behaviour, which vital's variants do not express.
   */
  let {
    variant = 'primary',
    href,
    onclick,
    size = 'md',
    class: klass = '',
    children,
    ...rest
  }: {
    variant?: 'primary' | 'secondary';
    href?: string;
    onclick?: (e: MouseEvent) => void;
    size?: 'sm' | 'md';
    class?: string;
    children?: Snippet;
  } = $props();

  /* Axle's primary is a solid accent with an opacity hover; vital's variants are reset to it. */
  const PRIMARY = 'hover:opacity-90';
  /* Axle's secondary is a canvas fill with a line border and a surface hover. */
  const SECONDARY = 'bg-canvas text-fg border border-line hover:bg-surface';
  /* Common to both: no vital select/wrap/justify/disabled defaults, Axle's gap and cursor. */
  const COMMON =
    'justify-normal gap-1.5 select-auto whitespace-normal disabled:opacity-100 cursor-pointer leading-normal';
  const SIZE: Record<'sm' | 'md', string> = { sm: 'px-4', md: 'px-5 text-[14px]' };

  const cls = $derived(cn(variant === 'primary' ? PRIMARY : SECONDARY, COMMON, SIZE[size], klass));
</script>

<VitalButton
  {variant}
  {size}
  {href}
  {onclick}
  type={href ? undefined : 'button'}
  class={cls}
  {...rest}
>
  {@render children?.()}
</VitalButton>
