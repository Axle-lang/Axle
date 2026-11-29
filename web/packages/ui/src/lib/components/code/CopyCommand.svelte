<script lang="ts">
  import Icon from '../atoms/Icon.svelte';

  /** Copyable command row (e.g. install script). */
  let { command = '', class: klass = '' }: { command?: string; class?: string } = $props();

  let copied = $state(false);
  function copy() {
    navigator.clipboard?.writeText(command);
    copied = true;
    setTimeout(() => (copied = false), 1400);
  }
</script>

<div
  class="flex items-center gap-3 rounded-xl border border-line bg-surface pl-4 pr-2 h-12 font-mono text-[13px] {klass}"
>
  <span class="text-accent select-none">$</span>
  <span class="text-fg truncate flex-1">{command}</span>
  <button
    type="button"
    onclick={copy}
    class="shrink-0 flex items-center gap-1.5 rounded-md px-2.5 h-8 text-[12px] font-sans text-muted hover:text-fg hover:bg-surface2 transition-colors"
  >
    <Icon name={copied ? 'check' : 'copy'} size={14} class={copied ? 'text-accent' : ''} />
    {copied ? 'Copied' : 'Copy'}
  </button>
</div>
