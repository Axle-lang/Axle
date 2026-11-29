<script lang="ts">
  import type { Snippet } from 'svelte';
  /**
   * Handwritten margin note. Wrap the keyword to underline in {#snippet} or
   * pass plain text; set `underline` to the substring you want hand-underlined.
   * Simplest usage: <HandNote>Because comfortable code should never cost you <span class="uline">performance</span>.</HandNote>
   */
  let {
    size = 21,
    class: klass = '',
    children
  }: { size?: number; class?: string; children?: Snippet } = $props();
</script>

<span class="note leading-[1.4] {klass}" style="font-size:{size}px">{@render children?.()}</span>
