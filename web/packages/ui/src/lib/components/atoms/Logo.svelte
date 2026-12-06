<script lang="ts">
  /** The Axle mark: an A inside a wheel, on the orange tile. */
  let { size = 22 }: { size?: number } = $props();

  // A page draws the mark in the header and the footer; each copy owns its
  // gradient so the two ids never collide.
  const instance = $props.id();
  const gradient = `axle-tile-${instance}`;
</script>

<svg width={size} height={size} viewBox="0 0 256 256" fill="none" aria-hidden="true">
  <defs>
    <linearGradient id={gradient} x1="40" y1="0" x2="216" y2="256" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#ff8a4c" />
      <stop offset="1" stop-color="#f23a00" />
    </linearGradient>
  </defs>
  <rect width="256" height="256" rx="60" fill="url(#{gradient})" />
  <circle cx="128" cy="132" r="86" stroke="#fff" stroke-opacity=".34" stroke-width="9" />
  <path
    fill="#fff"
    fill-rule="evenodd"
    d="M128 52 204 204H170L158 180H98L86 204H52ZM128 120 150 164H106Z"
  />
</svg>
