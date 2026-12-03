<script lang="ts">
  // A QR code of `text`, drawn by the backend as SVG (no network, no library in
  // the page). Used for the recovery code: a phone scans it to join.
  import { api } from "./api";
  import { t } from "./i18n/index.svelte";

  let { text }: { text: string } = $props();
  let svg = $state("");
  $effect(() => {
    const value = text;
    api
      .qrSvg(value)
      .then((s) => (svg = s))
      .catch(() => (svg = ""));
  });
</script>

{#if svg}
  <!-- The SVG comes from our own backend (qrcode crate), not from user input. -->
  <div class="qr" role="img" aria-label={t("device.qrLabel")}>{@html svg}</div>
{/if}

<style>
  .qr {
    width: 220px;
    height: 220px;
    background: #fff;
    border-radius: 12px;
    padding: 8px;
    align-self: center;
  }
  .qr :global(svg) {
    width: 100%;
    height: 100%;
  }
</style>
