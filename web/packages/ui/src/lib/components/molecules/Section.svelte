<script lang="ts">
  import type { Snippet } from 'svelte';
  import { Section as VitalSection } from '@mirabelle-labs/vital-ui/components/layout/Section';

  /**
   * Generic section shell: a full-width band with a centred 1180px column.
   * Vital's Section band; its vertical padding is Axle's 80px on every width.
   * Put all content (eyebrow, heading, body) inside as children.
   */
  let {
    muted = false,
    bordered = false,
    class: klass = '',
    children
  }: { muted?: boolean; bordered?: boolean; class?: string; children?: Snippet } = $props();
</script>

<VitalSection
  bg={muted ? 'surface' : 'transparent'}
  bordered={bordered ? 'top' : 'none'}
  padding="none"
  class="py-20 {klass}"
>
  <div class="max-w-[1180px] mx-auto px-6">
    {@render children?.()}
  </div>
</VitalSection>
