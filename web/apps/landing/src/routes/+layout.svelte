<script lang="ts">
  import type { LayoutProps } from './$types';
  import './layout.css';
  import favicon from '$lib/assets/favicon.svg';
  import { setSite, initI18n } from '@axle/ui';
  import { registerPageMessages } from '$lib/messages';
  import { route, version, origin } from '$lib/site';

  initI18n();
  registerPageMessages();
  // Inject version + cross-domain route() + origin (for SEO) into the tree.
  setSite({ route, version, origin });

  let { children }: LayoutProps = $props();
</script>

<svelte:head><link rel="icon" href={favicon} /></svelte:head>
{@render children()}
