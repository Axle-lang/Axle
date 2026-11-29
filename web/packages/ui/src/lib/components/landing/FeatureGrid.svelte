<script lang="ts">
  /**
   * Feature grid shell. `header` snippet = eyebrow + heading; `children` = the
   * <FeatureCard> cells. Route composes the cards.
   */
  import type { Snippet } from 'svelte';

  let {
    header,
    class: klass = '',
    children
  }: { header?: Snippet; class?: string; children?: Snippet } = $props();
</script>

<section class="border-t border-line bg-surface {klass}">
  <div class="max-w-[1180px] mx-auto px-6 py-20">
    {#if header}
      <div class="max-w-[620px]">{@render header()}</div>
    {/if}
    <div
      class="mt-10 grid sm:grid-cols-2 lg:grid-cols-3 gap-px bg-line rounded-2xl overflow-hidden border border-line"
    >
      {@render children?.()}
    </div>
  </div>
</section>
