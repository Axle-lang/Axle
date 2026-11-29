<script lang="ts">
  import { Button } from '@mirabelle-labs/vital-ui/components/button/Button';
  import { cn } from '@mirabelle-labs/vital-ui/utils';
  import Icon from './Icon.svelte';
  import Kbd from './Kbd.svelte';

  /**
   * Search trigger button (wire `onclick` to your command palette).
   * Vital's outline button, with Axle's surface, faint ink and left padding.
   */
  let {
    label = 'Search',
    onclick,
    class: klass = ''
  }: { label?: string; onclick?: () => void; class?: string } = $props();

  const cls = $derived(
    cn(
      'flex justify-normal gap-2 bg-surface pl-3 pr-2 h-9 text-[13px] font-normal text-faint select-auto whitespace-normal hover:bg-surface hover:border-faint',
      klass
    )
  );
</script>

<Button type="button" variant="outline" size="sm" {onclick} class={cls}>
  <Icon name="search" />
  <span>{label}</span>
  <Kbd class="ml-auto">⌘K</Kbd>
</Button>
