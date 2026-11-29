<script lang="ts">
  import type { IconName } from '../../utils/icons.js';
  import { icons } from '../../utils/icons.js';

  /**
   * Atomic icon. Pass either a known `name` (see lib/icons.js) or raw `paths`.
   */
  let {
    name,
    paths,
    size = 16,
    stroke = 1.7,
    class: klass = ''
  }: {
    name?: IconName;
    paths?: string[];
    size?: number;
    stroke?: number;
    class?: string;
  } = $props();

  const d = $derived(paths ?? (name ? icons[name] : undefined) ?? []);
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  stroke="currentColor"
  stroke-width={stroke}
  stroke-linecap="round"
  stroke-linejoin="round"
  class={klass}
  aria-hidden="true"
>
  {#each d as p}
    <path d={p} />
  {/each}
</svg>
