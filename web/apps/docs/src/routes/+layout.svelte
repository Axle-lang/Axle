<script>
  import './layout.css';
  import favicon from '$lib/assets/favicon.svg';
  import { setSite, initI18n } from '@axle-lang/ui';
  import { registerPageMessages } from '$lib/messages.js';
  import { route, version, origin } from '$lib/site.js';
  import nav from '$lib/nav.json';

  initI18n();
  registerPageMessages();
  // Inject version + cross-domain route() + sidebar nav + origin (SEO).
  setSite({ route, version, nav, origin });

  let { children } = $props();
</script>

<svelte:head><link rel="icon" href={favicon} /></svelte:head>
{@render children()}
