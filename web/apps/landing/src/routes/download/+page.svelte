<script lang="ts">
  // Download page — links straight to the latest release artifacts hosted on
  // the public R2 bucket (stable `latest/*` keys, overwritten each tag by the
  // release CI). Static like the rest of the landing app; no version logic
  // beyond the build-time site version, which tracks the same tag.
  import { Seo, Eyebrow, Button, Icon, type IconName } from '@axle/ui';
  import Shell from '$lib/components/Shell.svelte';
  import { K } from '$lib/messages';
  import { downloads, artifacts, version, route } from '$lib/site';
  import { t } from 'svelte-i18n';

  interface Platform {
    name: string;
    kind: string;
    desc: string;
    cta: string;
    href: string;
    icon: IconName;
  }

  const platforms: Platform[] = [
    {
      name: K.page.download.linuxName,
      kind: K.page.download.linuxKind,
      desc: K.page.download.linuxDesc,
      cta: K.page.download.linuxCta,
      href: downloads + artifacts.linux,
      icon: 'package'
    },
    {
      name: K.page.download.windowsName,
      kind: K.page.download.windowsKind,
      desc: K.page.download.windowsDesc,
      cta: K.page.download.windowsCta,
      href: downloads + artifacts.windows,
      icon: 'stack'
    },
    {
      name: K.page.download.vscodeName,
      kind: K.page.download.vscodeKind,
      desc: K.page.download.vscodeDesc,
      cta: K.page.download.vscodeCta,
      href: downloads + artifacts.vscode,
      icon: 'edit'
    }
  ];
</script>

<Seo title={$t(K.page.download.seoTitle)} description={$t(K.page.download.seoDesc)} />

<Shell>
  <section class="max-w-[1000px] mx-auto px-6 pt-14 pb-24">
    <Eyebrow>{$t(K.page.download.eyebrow)}</Eyebrow>
    <h1 class="text-[clamp(30px,4vw,44px)] font-semibold tracking-[-0.02em] mt-3 leading-[1.1]">
      {$t(K.page.download.title)}
    </h1>
    <p class="mt-4 text-[16px] leading-relaxed text-muted max-w-[62ch]">
      {$t(K.page.download.lead)}
    </p>
    <p class="mt-6 text-[13px] font-medium text-faint">
      {$t(K.page.download.latest, { values: { version } })}
    </p>

    <div class="mt-6 grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
      {#each platforms as p}
        <div class="flex flex-col rounded-lg border border-line bg-surface px-6 py-6">
          <div class="flex items-center gap-2">
            <Icon name={p.icon} stroke={2} />
            <h2 class="text-[16px] font-semibold tracking-[-0.01em]">{$t(p.name)}</h2>
          </div>
          <p class="mt-1 text-[12px] font-medium text-faint">{$t(p.kind)}</p>
          <p class="mt-3 flex-1 text-[14px] leading-relaxed text-muted">{$t(p.desc)}</p>
          <div class="mt-5">
            <Button href={p.href}>{$t(p.cta)} <Icon name="arrow" stroke={2} /></Button>
          </div>
        </div>
      {/each}
    </div>

    <p class="mt-8 text-[14px] text-muted">
      <a class="underline underline-offset-2 hover:text-fg" href={route('guide')}>
        {$t(K.page.download.sourceNote)}
      </a>
    </p>
  </section>
</Shell>
