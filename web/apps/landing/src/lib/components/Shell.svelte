<script lang="ts">
  // Marketing page chrome for the landing app: the in-app SiteHeader (which
  // carries the Download CTA) plus the shared design-system Footer. Replaces
  // @axle/ui's PageShell so the header can diverge from the generic one
  // while the footer stays in sync with the design system.
  import type { Snippet } from 'svelte';
  import { Footer } from '@axle/ui';
  import SiteHeader from './SiteHeader.svelte';

  let { onsearch, children }: { onsearch?: () => void; children?: Snippet } = $props();
</script>

<div class="font-sans antialiased text-fg bg-canvas min-h-screen">
  <SiteHeader {onsearch} />
  {@render children?.()}
  <Footer />
</div>
