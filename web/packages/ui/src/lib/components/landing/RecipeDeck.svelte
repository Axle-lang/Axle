<script lang="ts">
  import Code from '../code/Code.svelte';
  import Icon from '../atoms/Icon.svelte';
  import { cn } from '@mirabelle-labs/vital-ui/utils';

  /**
   * The scattered Console-card stack. Auto-advances; pauses on hover.
   * Click a card / dot / arrow to bring a recipe to the front.
   * Data comes from the route (parsed from content/recipes/*.md).
   */
  interface Recipe {
    file: string;
    title: string;
    note: string;
    src: string;
  }

  let {
    recipes = [],
    interval = 5000,
    class: klass = ''
  }: { recipes?: Recipe[]; interval?: number; class?: string } = $props();

  let index = $state(0);
  let paused = $state(false);
  let timer: ReturnType<typeof setTimeout>;

  const scatter = [
    'translate(-26px,10px) rotate(-6deg) scale(.94)',
    'translate(22px,15px) rotate(5deg) scale(.95)',
    'translate(-12px,30px) rotate(-3deg) scale(.93)',
    'translate(28px,4px) rotate(7deg) scale(.94)',
    'translate(6px,36px) rotate(-8deg) scale(.92)',
    'translate(-20px,24px) rotate(3deg) scale(.95)'
  ];
  const scatterZ = [22, 18, 26, 14, 20, 16];

  const active = $derived(recipes[index]);

  function schedule() {
    clearTimeout(timer);
    if (paused) return;
    timer = setTimeout(() => go(index + 1), interval);
  }
  function go(n: number) {
    const len = recipes.length;
    if (len === 0) return;
    index = ((n % len) + len) % len;
    schedule();
  }
  $effect(() => {
    // Read both synchronously so the effect re-arms when either changes.
    const _deps = [index, paused];
    schedule();
    return () => clearTimeout(timer);
  });

  function transformFor(i: number) {
    return i === index
      ? 'translate(0px,-10px) rotate(-0.5deg) scale(1.03)'
      : scatter[i % scatter.length];
  }
  function zFor(i: number) {
    return i === index ? 60 : scatterZ[i % scatterZ.length];
  }
</script>

<div
  class={klass}
  onmouseenter={() => (paused = true)}
  onmouseleave={() => (paused = false)}
  role="group"
>
  <div class="relative h-[372px]">
    {#each recipes as r, i}
      <button
        type="button"
        onclick={() => go(i)}
        class="absolute inset-x-0 top-1 text-left rounded-xl border border-white/10 bg-codebg dark-code overflow-hidden shadow-2xl shadow-black/40 cursor-pointer transition-all duration-500"
        style="transform:{transformFor(i)};z-index:{zFor(i)};opacity:{i === index
          ? 1
          : 0.84};transition-timing-function:cubic-bezier(.2,.7,.2,1)"
      >
        <div class="flex items-center gap-2 px-4 h-10 border-b border-white/[0.08]">
          <span class="h-2.5 w-2.5 rounded-full bg-[#ff5f57]"></span>
          <span class="h-2.5 w-2.5 rounded-full bg-[#febc2e]"></span>
          <span class="h-2.5 w-2.5 rounded-full bg-[#28c840]"></span>
          <span class="ml-2 text-[12px] text-white/45 font-mono">{r.file}</span>
        </div>
        <div class="px-5 py-4 h-[268px] overflow-hidden">
          <Code code={r.src} fontSize={12.5} lineHeight={19} />
        </div>
      </button>
    {/each}
  </div>

  <!-- Fixed height so a 1- vs 2-line note never reflows the sections below. -->
  <div class="mt-6 h-[76px] overflow-hidden">
    {#if active}
      <div class="text-[15px] font-semibold tracking-tight truncate">{active.title}</div>
      <div class="mt-1.5 flex items-start gap-2 text-[13px] text-muted">
        <span class="mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full bg-accent"></span>
        <span class="leading-relaxed line-clamp-2">{active.note}</span>
      </div>
    {/if}
  </div>

  <div class="mt-4 flex items-center gap-3">
    <button
      type="button"
      aria-label="Previous recipe"
      onclick={() => go(index - 1)}
      class="h-9 w-9 grid place-items-center rounded-lg border border-line text-muted hover:text-fg hover:bg-surface transition-colors shrink-0"
      ><Icon name="prev" /></button
    >
    <div class="flex-1 flex justify-center items-center gap-2">
      {#each recipes as _, i}
        <button
          type="button"
          aria-label="Go to recipe {i + 1}"
          onclick={() => go(i)}
          class={cn(
            'h-1.5 rounded-full transition-all',
            i === index ? 'w-5 bg-accent' : 'w-1.5 bg-fg/20 hover:bg-fg/40'
          )}
        ></button>
      {/each}
    </div>
    <button
      type="button"
      aria-label="Next recipe"
      onclick={() => go(index + 1)}
      class="h-9 w-9 grid place-items-center rounded-lg border border-line text-muted hover:text-fg hover:bg-surface transition-colors shrink-0"
      ><Icon name="next" /></button
    >
  </div>
</div>
