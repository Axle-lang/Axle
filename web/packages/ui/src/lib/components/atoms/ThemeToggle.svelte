<script lang="ts">
  import { IconButton } from '@mirabelle-labs/vital-ui/components/button/IconButton';
  import { cn } from '@mirabelle-labs/vital-ui/utils';
  import Icon from './Icon.svelte';

  /** Toggles the `dark` class on <html> and persists the choice. */
  let { class: klass = '' }: { class?: string } = $props();

  let dark = $state(false);

  $effect(() => {
    // init from storage / system once on mount
    const saved = localStorage.getItem('axle-theme');
    dark = saved ? saved === 'dark' : document.documentElement.classList.contains('dark');
    document.documentElement.classList.toggle('dark', dark);
  });

  function toggle() {
    dark = !dark;
    document.documentElement.classList.toggle('dark', dark);
    localStorage.setItem('axle-theme', dark ? 'dark' : 'light');
  }

  /* Axle's toggle is a bordered 36px square with a muted glyph; its hover changes the glyph only. */
  const cls = $derived(
    cn(
      'size-9 grid place-items-center border border-line bg-surface text-muted hover:text-fg hover:bg-surface',
      klass
    )
  );
</script>

<IconButton type="button" aria-label="Toggle theme" onclick={toggle} class={cls}>
  <Icon name="theme" />
</IconButton>
