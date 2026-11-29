<script lang="ts">
  /** The Axle axle/wordmark glyph. */
  let { size = 22 }: { size?: number } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="none" aria-hidden="true">
  <circle cx="6" cy="12" r="3" stroke="currentColor" stroke-width="2" />
  <circle cx="18" cy="12" r="3" stroke="currentColor" stroke-width="2" />
  <line
    x1="9"
    y1="12"
    x2="15"
    y2="12"
    stroke="var(--accent)"
    stroke-width="2.6"
    stroke-linecap="round"
  />
</svg>
