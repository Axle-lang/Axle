<script lang="ts">
  /**
   * Closing CTA shell — centered. All content (kicker, heading, buttons) in children.
   */
  import type { Snippet } from 'svelte';

  let { class: klass = '', children }: { class?: string; children?: Snippet } = $props();
</script>

<section class="max-w-[1180px] mx-auto px-6 py-24 text-center {klass}">
  {@render children?.()}
</section>
