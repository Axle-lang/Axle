<script lang="ts">
  import { highlight } from '../../utils/tokenizer.js';

  /** Syntax-highlighted code. Renders inside a <pre><code>. */
  let {
    code = '',
    fontSize = 13,
    lineHeight = 22,
    class: klass = ''
  }: {
    code?: string;
    fontSize?: number;
    lineHeight?: number;
    class?: string;
  } = $props();
  const html = $derived(highlight(code));
</script>

<pre class="m-0 font-mono overflow-x-auto axle-scroll {klass}" style="white-space:pre"><code
    class="font-mono block"
    style="font-size:{fontSize}px;line-height:{lineHeight}px">{@html html}</code
  ></pre>
