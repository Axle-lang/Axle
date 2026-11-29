<script lang="ts">
  // Prev / Next footer for doc pages.
  let {
    prev,
    next
  }: {
    prev?: { label: string; href: string };
    next?: { label: string; href: string };
  } = $props();
</script>

<div class="mt-14 pt-6 border-t border-line flex items-center justify-between">
  {#if prev}
    <a href={prev.href} class="flex flex-col gap-1 text-[13px] text-muted hover:text-fg">
      <span class="text-faint">Previous</span>
      <span class="font-medium">← {prev.label}</span>
    </a>
  {:else}
    <span></span>
  {/if}
  {#if next}
    <a href={next.href} class="flex flex-col gap-1 text-right text-[13px] text-muted hover:text-fg">
      <span class="text-faint">Next</span>
      <span class="font-medium text-accent">{next.label} →</span>
    </a>
  {/if}
</div>
