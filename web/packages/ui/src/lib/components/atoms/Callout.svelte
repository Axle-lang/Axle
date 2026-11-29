<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';
  /** Info / note banner with accent left border. */
  let { class: klass = '', children }: { class?: string; children?: Snippet } = $props();
</script>

<div class="flex gap-3 rounded-xl border-l-2 border-accent bg-accent-soft px-5 py-4 {klass}">
  <span class="text-accent mt-0.5 shrink-0"><Icon name="info" size={18} /></span>
  <p class="text-[14px] leading-relaxed text-fg">{@render children?.()}</p>
</div>
