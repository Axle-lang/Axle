<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { IconName } from '../../utils/icons.js';
  import Icon from '../atoms/Icon.svelte';
  /**
   * One feature cell. Description goes in children.
   */
  let { icon, title, children }: { icon?: IconName; title: string; children?: Snippet } = $props();
</script>

<div class="bg-canvas p-7 flex flex-col gap-3 hover:bg-surface transition-colors">
  {#if icon}
    <div class="h-9 w-9 grid place-items-center rounded-lg bg-accent-soft text-accent">
      <Icon name={icon} size={18} />
    </div>
  {/if}
  <h3 class="text-[16px] font-semibold tracking-tight mt-1">{title}</h3>
  <p class="text-[14px] leading-relaxed text-muted">{@render children?.()}</p>
</div>
