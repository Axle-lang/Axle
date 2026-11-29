<script lang="ts">
  /**
   * Hero shell. Left column = `children` (kicker, headline, lead, actions).
   * Right column = the `media` snippet (e.g. <RecipeDeck />). The route owns
   * all the actual content.
   */
  import type { Snippet } from 'svelte';

  let {
    media,
    class: klass = '',
    children
  }: { media?: Snippet; class?: string; children?: Snippet } = $props();
</script>

<section
  class="max-w-[1180px] mx-auto px-6 pt-16 pb-12 grid lg:grid-cols-[1fr_minmax(0,560px)] gap-12 lg:gap-16 items-center {klass}"
>
  <div>{@render children?.()}</div>
  {#if media}
    <div class="lg:pl-4">{@render media()}</div>
  {/if}
</section>
