<script lang="ts">
  import type { Snippet } from 'svelte';

  /**
   * Dark code window with macOS traffic lights and a filename tab.
   * Always uses the dark syntax palette (.dark-code).
   */
  let {
    file = '',
    meta = '',
    lights = true,
    class: klass = '',
    header,
    children,
    footer
  }: {
    file?: string;
    meta?: string;
    lights?: boolean;
    class?: string;
    header?: Snippet;
    children?: Snippet;
    footer?: Snippet;
  } = $props();
</script>

<div
  class="rounded-xl border border-black/10 dark:border-white/10 bg-codebg dark-code overflow-hidden {klass}"
>
  <div class="flex items-center gap-2 px-4 h-10 border-b border-white/[0.08]">
    {#if lights}
      <span class="h-2.5 w-2.5 rounded-full bg-[#ff5f57]"></span>
      <span class="h-2.5 w-2.5 rounded-full bg-[#febc2e]"></span>
      <span class="h-2.5 w-2.5 rounded-full bg-[#28c840]"></span>
    {/if}
    {#if file}<span class="ml-2 text-[12px] text-white/45 font-mono">{file}</span>{/if}
    {@render header?.()}
    {#if meta}<span class="ml-auto text-[11px] text-white/30 font-mono">{meta}</span>{/if}
  </div>
  <div class="p-5">{@render children?.()}</div>
  {@render footer?.()}
</div>
