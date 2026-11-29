<script lang="ts">
  import Logo from '../atoms/Logo.svelte';
  import Badge from '../atoms/Badge.svelte';
  import Icon from '../atoms/Icon.svelte';
  import SearchButton from '../atoms/SearchButton.svelte';
  import ThemeToggle from '../atoms/ThemeToggle.svelte';
  import { getSite } from '../../site/site.js';
  import { t } from 'svelte-i18n';
  import { K } from '../../i18n/index.js';

  // Docs top bar (slimmer than the landing header). Version + repo link
  // come from the site context (injected by the app layout).
  let { crumb = '', onsearch }: { crumb?: string; onsearch?: () => void } = $props();

  const { route, version } = getSite();
</script>

<header class="sticky top-0 z-[70] h-14 border-b border-line bg-canvas/85 backdrop-blur-md">
  <div class="h-full px-5 flex items-center gap-4">
    <a href={route('home')} class="flex items-center gap-2.5 select-none shrink-0 text-fg">
      <Logo size={20} />
      <span class="text-[15.5px] font-semibold tracking-tight">Axle</span>
      <Badge class="ml-0.5 px-1.5 text-[10.5px] text-faint">{version}</Badge>
    </a>

    {#if crumb}
      <span class="hidden md:flex items-center gap-2 text-[13px] text-muted min-w-0">
        <span class="text-line">/</span>
        <span class="truncate">{crumb}</span>
      </span>
    {/if}

    <div class="ml-auto flex items-center gap-2">
      <SearchButton class="hidden sm:flex w-[200px]" label={$t(K.search.docs)} onclick={onsearch} />
      <ThemeToggle />
      <a
        href={route('repo')}
        aria-label="Repository"
        class="hidden sm:grid h-9 w-9 place-items-center rounded-lg border border-line bg-surface text-muted hover:text-fg transition-colors"
        ><Icon name="git" /></a
      >
    </div>
  </div>
</header>
