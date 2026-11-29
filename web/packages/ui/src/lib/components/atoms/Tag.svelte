<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { IconName } from '../../utils/icons.js';
  import { Tag as VitalTag } from '@mirabelle-labs/vital-ui/components/badge/Tag';
  import { cn } from '@mirabelle-labs/vital-ui/utils';
  import Icon from './Icon.svelte';

  /**
   * Small uppercase accent pill with an optional leading icon (the
   * "Package" / "Reference" / "Benchmarks" kind labels). Vital's primary tag.
   */
  let {
    icon = '',
    class: klass = '',
    children
  }: { icon?: IconName | ''; class?: string; children?: Snippet } = $props();

  const cls = $derived(
    cn(
      'rounded-md h-auto px-2 py-0.5 text-[11px] font-semibold uppercase tracking-wider leading-normal',
      klass
    )
  );
</script>

<VitalTag color="primary" size="md" class={cls}>
  {#if icon}<Icon name={icon} size={13} />{/if}{@render children?.()}
</VitalTag>
