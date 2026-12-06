<script lang="ts">
  // Per-page SEO head: title, description, canonical, Open Graph, Twitter.
  // Canonical/OG URL is built from the site origin (injected via setSite)
  // + the current path.
  import { page } from '$app/state';
  import { getSite } from '../site/site.js';

  let {
    title = '',
    description = '',
    image = ''
  }: { title?: string; description?: string; image?: string } = $props();

  const { origin = '' } = getSite();
  const url = $derived(origin + page.url.pathname);
  const fullTitle = $derived(
    !title ? 'Axle' : title.startsWith('Axle') ? title : `${title} · Axle`
  );
  // Every page shares the repository's social preview unless it brings its own.
  const preview = $derived(image || `${origin}/axle-social.png`);
  const card = 'summary_large_image';
</script>

<svelte:head>
  <title>{fullTitle}</title>
  {#if description}<meta name="description" content={description} />{/if}
  <link rel="canonical" href={url} />

  <meta property="og:type" content="website" />
  <meta property="og:site_name" content="Axle" />
  <meta property="og:title" content={fullTitle} />
  {#if description}<meta property="og:description" content={description} />{/if}
  <meta property="og:url" content={url} />
  <meta property="og:image" content={preview} />

  <meta name="twitter:card" content={card} />
  <meta name="twitter:title" content={fullTitle} />
  {#if description}<meta name="twitter:description" content={description} />{/if}
  <meta name="twitter:image" content={preview} />
</svelte:head>
