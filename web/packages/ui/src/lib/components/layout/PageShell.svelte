<script lang="ts">
  import type { Snippet } from 'svelte';
  // Marketing page chrome: header + content + footer on the base canvas.
  // Used by every landing-side page so the wrapper lives in one place.
  import Header from '../nav/Header.svelte';
  import Footer from '../nav/Footer.svelte';

  let { children }: { children?: Snippet } = $props();
</script>

<div class="font-sans antialiased text-fg bg-canvas min-h-screen">
  <Header />
  {@render children?.()}
  <Footer />
</div>
