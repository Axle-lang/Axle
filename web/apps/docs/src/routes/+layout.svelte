<script lang="ts">
  import type { NavSection } from '$lib/types';
  import type { LayoutProps } from './$types';
  import './layout.css';
  import favicon from '$lib/assets/favicon.svg';
  import { setSite, initI18n } from '@axle/ui';
  import { registerPageMessages } from '$lib/messages';
  import { route, version, origin } from '$lib/site';
  import navJson from '$lib/nav.json';

  const nav: NavSection[] = navJson;

  initI18n();
  registerPageMessages();
  // Inject version + cross-domain route() + sidebar nav + origin (SEO).
  setSite({ route, version, nav, origin });

  let { children }: LayoutProps = $props();
</script>

<svelte:head><link rel="icon" href={favicon} /></svelte:head>
{@render children()}
