<script lang="ts">
  // A QR code of `text`, drawn by the backend as SVG (no network, no library in
  // the page). `device`: the code of "Add device" instead, which only the backend
  // knows, because it also carries the Google client.
  import { api } from "./api";
  import { t } from "./i18n/index.svelte";

  let { text = "", device = false }: { text?: string; device?: boolean } = $props();
  let svg = $state("");
  $effect(() => {
    (device ? api.deviceQr() : api.qrSvg(text))
      .then((s) => (svg = s))
      .catch(() => (svg = ""));
  });
</script>

{#if svg}
  <!-- The SVG comes from our own backend (qrcode crate), not from user input. -->
  <div class={["qr", { device }]} role="img" aria-label={t("device.qrLabel")}>{@html svg}</div>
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
  /* More in it, so more modules: larger, or a camera has a hard time. */
  .device {
    width: 100%;
    max-width: 320px;
    height: auto;
    aspect-ratio: 1;
    box-sizing: border-box;
  }
  .qr :global(svg) {
    display: block;
    width: 100%;
    height: 100%;
  }
</style>
