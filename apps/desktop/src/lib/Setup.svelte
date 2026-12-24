<script lang="ts">
  import { t } from "./i18n/index.svelte";
  import { api, type Provider } from "./api";
  import Qr from "./Qr.svelte";
  import { jsonAccept } from "./files";

  /** Phones have a camera scanner (plugin); desktops type or paste the code. */
  const canScan = /Android|iPhone|iPad/i.test(navigator.userAgent);

  /** Plugin errors arrive as `{ message }` objects on Android, not as strings. */
  function message(e: unknown): string {
    if (e && typeof e === "object" && "message" in e) return String(e.message);
    return String(e);
  }

  async function scanCode() {
    error = "";
    let back: { unregister: () => Promise<void> } | undefined;
    try {
      const scanner = await import("@tauri-apps/plugin-barcode-scanner");
      let perm = await scanner.checkPermissions();
      if (perm !== "granted") perm = await scanner.requestPermissions();
      if (perm !== "granted") {
        error = t("setup.cameraDenied");
        return;
      }
      // The full-screen camera has no controls of its own: the back button
      // cancels the scan (Android) instead of closing the app.
      try {
        const { onBackButtonPress } = await import("@tauri-apps/api/app");
        back = await onBackButtonPress(() => void scanner.cancel().catch(() => {}));
      } catch {
        /* no back button (iOS) */
      }
      let result;
      try {
        result = await scanner.scan({ formats: [scanner.Format.QRCode], windowed: false });
      } catch (e) {
        if (/cancel/i.test(message(e))) return;
        throw e;
      }
      input = result.content.trim();
      if (input) await join();
    } catch (e) {
      error = message(e);
    } finally {
      await back?.unregister().catch(() => {});
    }
  }

  /** `connect` alone: the folder is set up, only the sign-in is missing. */
  let { onDone, start = "choose" }: { onDone: () => void; start?: "choose" | "connect" } = $props();

  // svelte-ignore state_referenced_locally
  let mode = $state<"choose" | "join" | "code" | "connect">(start);
  /** Provider picked in the connect step; set while its client file is missing. */
  let provider = $state<Provider | null>(null);
  let needsClient = $state(false);
  let dir = $state("");
  let waiting = $state(false);

  const GUIDE: Record<Provider, string> = {
    google: "https://github.com/kaboome-org/kaboome/blob/main/docs/GOOGLE_SETUP.md",
    outlook: "https://github.com/kaboome-org/kaboome/blob/main/docs/OUTLOOK_SETUP.md",
  };

  /** After the key: sign in the private calendar, unless that is done already. */
  async function toConnect() {
    try {
      const s = await api.status();
      if (s.ready) return onDone();
    } catch {
      /* ask anyway */
    }
    mode = "connect";
  }

  /** Sign in the private calendar with `p`; first asks for the client file if
   *  this device has none for that provider. */
  async function connect(p: Provider) {
    busy = true;
    error = "";
    provider = p;
    try {
      const s = await api.status();
      dir = s.dir;
      const priv = s.accounts.find((a) => a.private);
      if (priv && priv.provider !== p) await api.setAccountProvider(priv.account, p);
      if (!s.clients[p]) {
        needsClient = true;
        return;
      }
      needsClient = false;
      waiting = true;
      await api.login(priv?.account ?? "private");
      onDone();
    } catch (e) {
      error = t("toast.signInFailed", { error: String(e) });
    } finally {
      waiting = false;
      busy = false;
    }
  }

  async function pickClient(e: Event) {
    const el = e.target as HTMLInputElement;
    const file = el.files?.[0];
    el.value = "";
    if (!file || !provider) return;
    error = "";
    try {
      await api.importClient(provider, await file.text());
    } catch (err) {
      error = t("clientSetup.invalid", { error: String(err) });
      return;
    }
    await connect(provider);
  }

  function openGuide(p: Provider) {
    api.openUrl(GUIDE[p]).catch((e) => (error = String(e)));
  }
  let code = $state("");
  let input = $state("");
  let saved = $state(false);
  let busy = $state(false);
  let error = $state("");

  async function create() {
    busy = true;
    error = "";
    try {
      code = await api.setupCreate();
      mode = "code";
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function join() {
    busy = true;
    error = "";
    try {
      await api.setupJoin(input);
      await toConnect();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function copy() {
    try {
      await navigator.clipboard.writeText(code);
    } catch {
      /* the code is selectable as text as well */
    }
  }
</script>

<section class="setup" aria-labelledby="setup-title">
  <h2 id="setup-title">{t("setup.title")}</h2>

  {#if mode === "choose"}
    <p>{t("setup.notYet")}</p>
    <div class="choices">
      <button class="choice" onclick={create} disabled={busy}>
        <strong>{t("setup.new")}</strong>
        <span>{t("setup.newHint")}</span>
      </button>
      <button class="choice" onclick={() => (mode = "join")} disabled={busy}>
        <strong>{t("setup.join")}</strong>
        <span>{t("setup.joinHint")}</span>
      </button>
    </div>
  {:else if mode === "join"}
    <label for="recovery-input">{t("setup.codeLabel")}</label>
    <p class="hint">{t("setup.codeWhere")}</p>
    {#if canScan}
      <button class="btn primary" onclick={scanCode} disabled={busy}>{t("setup.scan")}</button>
    {/if}
    <textarea id="recovery-input" rows="3" bind:value={input} autocomplete="off" autocapitalize="characters" spellcheck="false"></textarea>
    <div class="row">
      <button class="btn" onclick={() => (mode = "choose")}>{t("setup.back")}</button>
      <button class="btn primary" onclick={join} disabled={busy || !input.trim()}>{t("setup.connect")}</button>
    </div>
  {:else if mode === "code"}
    <p><strong>{t("setup.yourCodeStrong")}</strong> {t("setup.yourCode")}</p>
    <Qr text={code} />
    <output class="code" aria-label={t("common.recoveryCode")}>{code}</output>
    <div class="row">
      <button class="btn" onclick={copy}>{t("common.copy")}</button>
      <label class="check"><input type="checkbox" bind:checked={saved} /> {t("setup.saved")}</label>
      <span class="spacer"></span>
      <button class="btn primary" onclick={toConnect} disabled={!saved}>{t("setup.continue")}</button>
    </div>
  {:else if mode === "connect" && provider && needsClient}
    {@const p = provider}
    <h3>{t(p === "google" ? "clientSetup.titleGoogle" : "clientSetup.titleOutlook")}</h3>
    <p>{t(p === "google" ? "clientSetup.whyGoogle" : "clientSetup.whyOutlook")}</p>
    <ol>
      <li>
        {t(p === "google" ? "clientSetup.step1Google" : "clientSetup.step1Outlook")}
        <button class="link" onclick={() => openGuide(p)}>{t("clientSetup.guide")}</button>
      </li>
      <li>{t(p === "google" ? "clientSetup.step2Google" : "clientSetup.step2Outlook")}</li>
    </ol>
    <p class="hint">{t(p === "google" ? "clientSetup.folderGoogle" : "clientSetup.folderOutlook", { dir })}</p>
    <div class="row">
      <button class="btn" onclick={() => ((needsClient = false), (provider = null), (error = ""))}>{t("setup.back")}</button>
      <span class="spacer"></span>
      <button class="btn" onclick={() => connect(p)} disabled={busy}>{t("setup.retry")}</button>
      <label class="btn primary">
        {t("clientSetup.pick")}
        <input type="file" accept={jsonAccept()} hidden onchange={pickClient} />
      </label>
    </div>
  {:else if mode === "connect"}
    <h3>{t("setup.connectTitle")}</h3>
    <p>{t("setup.connectWhy")}</p>
    <div class="choices">
      <button class="choice" onclick={() => connect("google")} disabled={busy} aria-busy={waiting && provider === "google"}>
        <strong>{t("setup.connectGoogle")}</strong>
        <span>{t("setup.connectGoogleHint")}</span>
      </button>
      <button class="choice" onclick={() => connect("outlook")} disabled={busy} aria-busy={waiting && provider === "outlook"}>
        <strong>{t("setup.connectOutlook")}</strong>
        <span>{t("setup.connectOutlookHint")}</span>
      </button>
    </div>
    {#if waiting}<p class="hint" role="status">{t("setup.connectWaiting")}</p>{/if}
    <div class="row">
      <span class="spacer"></span>
      <button class="btn" onclick={onDone} disabled={waiting}>{t("setup.later")}</button>
    </div>
    <p class="hint">{t("setup.laterHint")}</p>
  {/if}

  {#if error}<div class="error" role="alert">{error}</div>{/if}
</section>

<style>
  .setup {
    padding: 48px 24px;
    max-width: 640px;
    margin: 0 auto;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  h2 {
    margin: 0;
    font-size: 24px;
    font-weight: 500;
  }
  p {
    margin: 0;
  }
  h3 {
    margin: 8px 0 0;
    font-size: 18px;
    font-weight: 500;
  }
  ol {
    margin: 0;
    padding-left: 20px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    color: var(--accent);
    text-decoration: underline;
  }
  .hint {
    color: var(--text-soft);
    font-size: 13px;
    margin-top: -8px;
  }
  .choices {
    display: grid;
    gap: 12px;
  }
  .choice {
    display: flex;
    flex-direction: column;
    gap: 4px;
    text-align: left;
    border: 1px solid var(--line);
    background: var(--surface);
    border-radius: 12px;
    padding: 16px 18px;
  }
  .choice:hover {
    background: var(--bg-hover);
  }
  .choice span {
    color: var(--text-soft);
    font-size: 13px;
  }
  label {
    font-weight: 500;
  }
  .code {
    display: block;
    font: 600 16px/1.6 ui-monospace, "SF Mono", Menlo, monospace;
    word-break: break-all;
    background: var(--bg-hover);
    border-radius: 8px;
    padding: 12px 14px;
    user-select: text;
  }
  textarea {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .check {
    font-weight: 400;
    display: inline-flex;
    gap: 6px;
    align-items: center;
  }
  .spacer {
    flex: 1;
  }
  .error {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 8px 12px;
  }
</style>
