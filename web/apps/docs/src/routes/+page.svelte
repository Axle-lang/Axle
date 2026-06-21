<script>
  import { DocLayout, Seo } from '@axle-lang/ui';
  import { K } from '$lib/messages.js';
  import { route } from '$lib/site.js';
  import { t } from 'svelte-i18n';

  const toc = [
    { id: 'intro', label: $t(K.page.docs.introLabel) },
    { id: 'next', label: $t(K.page.docs.next) }
  ];
</script>

<Seo title={$t(K.page.docs.seoTitle)} description={$t(K.page.docs.seoDesc)} />

<DocLayout
  crumb={$t(K.page.docs.crumb)}
  {toc}
  next={{ label: $t(K.action.apiReference), href: route('reference') }}
>
  <h1 class="text-[34px] font-semibold tracking-[-0.02em]" id="intro">{$t(K.page.docs.title)}</h1>
  <p class="mt-4 text-[17px] leading-[1.65] text-muted">{$t(K.page.docs.intro)}</p>
  <h2 class="mt-10 text-[20px] font-semibold tracking-tight scroll-mt-20" id="next">
    {$t(K.page.docs.next)}
  </h2>
  <p class="mt-3 text-[15px] leading-relaxed text-muted">{$t(K.page.docs.nextBody)}</p>
</DocLayout>
