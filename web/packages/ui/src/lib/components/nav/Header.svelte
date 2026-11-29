<script lang="ts">
  import Logo from '../atoms/Logo.svelte';
  import Badge from '../atoms/Badge.svelte';
  import Button from '../atoms/Button.svelte';
  import Icon from '../atoms/Icon.svelte';
  import SearchButton from '../atoms/SearchButton.svelte';
  import ThemeToggle from '../atoms/ThemeToggle.svelte';
  import { getSite } from '../../site/site.js';
  import { t } from 'svelte-i18n';
  import { K } from '../../i18n/index.js';

  // Landing top bar. Version + links come from the site context; labels
  // from i18n ($t). Nothing is hardcoded at the call site.
  let { onsearch }: { onsearch?: () => void } = $props();

  const { route, version } = getSite();
  const links = $derived([
    { label: $t(K.nav.guide), href: route('guide') },
    { label: $t(K.nav.reference), href: route('reference') },
    { label: $t(K.nav.benchmarks), href: route('benchmarks') }
  ]);
</script>

<header class="sticky top-0 z-[70] border-b border-line bg-canvas/80 backdrop-blur-md">
  <div class="max-w-[1180px] mx-auto px-6 h-16 flex items-center gap-6">
    <a href={route('home')} class="flex items-center gap-2.5 select-none text-fg">
      <Logo />
      <span class="text-[17px] font-semibold tracking-tight">Axle</span>
      <Badge class="ml-0.5">{version}</Badge>
    </a>

    <nav class="hidden md:flex items-center gap-0.5 ml-2 text-[14px]">
      {#each links as link}
        <a
          href={link.href}
          class="px-3 py-2 rounded-md text-muted hover:text-fg hover:bg-surface transition-colors"
          >{link.label}</a
        >
      {/each}
    </nav>

    <div class="ml-auto flex items-center gap-2">
      <SearchButton class="hidden sm:flex" onclick={onsearch} />
      <ThemeToggle />
      <a
        href={route('repo')}
        aria-label="Repository"
        class="hidden sm:grid h-9 w-9 place-items-center rounded-lg border border-line bg-surface text-muted hover:text-fg transition-colors"
        ><Icon name="git" /></a
      >
      <Button href={route('guide')} size="sm">{$t(K.nav.getStarted)}</Button>
    </div>
  </div>
</header>
