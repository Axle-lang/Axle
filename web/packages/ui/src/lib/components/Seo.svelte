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
  const card = $derived(image ? 'summary_large_image' : 'summary');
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
  {#if image}<meta property="og:image" content={image} />{/if}

  <meta name="twitter:card" content={card} />
  <meta name="twitter:title" content={fullTitle} />
  {#if description}<meta name="twitter:description" content={description} />{/if}
  {#if image}<meta name="twitter:image" content={image} />{/if}
</svelte:head>
