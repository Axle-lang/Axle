<script>
  // Marketing page chrome for the landing app: the in-app SiteHeader (which
  // carries the Download CTA) plus the shared design-system Footer. Replaces
  // @axle-lang/ui's PageShell so the header can diverge from the generic one
  // while the footer stays in sync with the design system.
  import { Footer } from '@axle-lang/ui';
  import SiteHeader from './SiteHeader.svelte';

  let { onsearch, children } = $props();
</script>

<div class="font-sans antialiased text-fg bg-canvas min-h-screen">
  <SiteHeader {onsearch} />
  {@render children?.()}
  <Footer />
</div>
