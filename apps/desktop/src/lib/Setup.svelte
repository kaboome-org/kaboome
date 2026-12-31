<script lang="ts">
  import { t } from "./i18n/index.svelte";
  import { api, emptyTask, type FocusHours as Hours, type Provider } from "./api";
  import FocusHours from "./FocusHours.svelte";
  import logoUrl from "../../../../brand/logo.svg";
  import { fmtMinutes } from "./dates";
  import Icon from "./Icon.svelte";
  import SetupPicture from "./SetupPicture.svelte";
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
      // Not into the input field: it may carry the Google client.
      const scanned = result.content.trim();
      if (scanned) await join(scanned);
    } catch (e) {
      error = message(e);
    } finally {
      await back?.unregister().catch(() => {});
    }
  }

  /** `connect` alone: the folder is set up, only the sign-in is missing. */
  let { onDone, start = "choose" }: { onDone: () => void; start?: "choose" | "connect" } = $props();

  // svelte-ignore state_referenced_locally
  let mode = $state<"choose" | "join" | "code" | "connect" | "hours" | "first">(start);
  // svelte-ignore state_referenced_locally
  const only = start === "connect";
  /** The steps of a new setup; a second device has no code to note. */
  let fresh = $state(false);
  const steps = $derived(fresh ? (["code", "connect", "hours", "first"] as const) : (["join", "connect", "first"] as const));
  const step = $derived((steps as readonly string[]).indexOf(mode));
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
      if (s.ready) return toFirst();
    } catch {
      /* ask anyway */
    }
    mode = "connect";
  }

  /** The last step: a first task, and whether this device rings. Only the sign-in was asked for: done. */
  function toFirst() {
    if (only) return onDone();
    // A second device gets the hours with the first sync.
    mode = fresh && mode === "connect" ? "hours" : "first";
    api.deviceAlerts().then((on) => (rings = on)).catch(() => {});
  }
  let hours = $state<Hours | null>(null);
  async function saveHours() {
    busy = true;
    error = "";
    try {
      if (hours) await api.setFocusHours($state.snapshot(hours));
      mode = "first";
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
  let task = $state("");
  let duration = $state(60);
  let rings = $state(true);
  async function finish() {
    busy = true;
    error = "";
    try {
      await api.setDeviceAlerts(rings);
      if (task.trim()) await api.saveTask({ ...emptyTask(), title: task.trim(), duration_min: duration }, false);
      onDone();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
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
      toFirst();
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
  let copied = $state(false);
  let input = $state("");
  let saved = $state(false);
  let busy = $state(false);
  let error = $state("");

  async function create() {
    busy = true;
    error = "";
    try {
      code = await api.setupCreate();
      fresh = true;
      mode = "code";
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function join(code: string) {
    busy = true;
    error = "";
    try {
      await api.setupJoin(code);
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
      copied = true;
    } catch {
      /* the code is selectable as text as well */
    }
  }
</script>

<div class="setup">
  <section class="side" aria-labelledby="setup-title">
    <header>
      <img src={logoUrl} alt="" />
      <span>Kaboome</span>
      {#if step >= 0 && !only}<small>{t("setup.step", { n: step + 1, of: steps.length })}</small>{/if}
    </header>
    {#if step >= 0 && !only}
      <div class="dots" aria-hidden="true">{#each steps as s, i (s)}<i class={{ on: i <= step }}></i>{/each}</div>
    {/if}

    <div class={["body", { welcome: mode === "choose" }]}>
      {#if mode === "choose"}
        <h1 id="setup-title">{t("setup.welcome")}</h1>
        <p>{t("setup.welcomeText")}</p>
        <p class="small">{t("setup.notYet")}</p>
      {:else if mode === "join"}
        <h1 id="setup-title">{t("setup.joinTitle")}</h1>
        <p>{t("setup.codeWhere")}</p>
        {#if canScan}
          <button class="btn tonal big" onclick={scanCode} disabled={busy}><Icon name="devices" size={22} />{t("setup.scan")}</button>
        {/if}
        <label for="recovery-input">{t("setup.codeLabel")}</label>
        <textarea id="recovery-input" rows="3" bind:value={input} autocomplete="off" autocapitalize="characters" spellcheck="false"></textarea>
      {:else if mode === "code"}
        <h1 id="setup-title">{t("setup.codeTitle")}</h1>
        <p><strong>{t("setup.yourCodeStrong")}</strong> {t("setup.yourCode")}</p>
        <div class="codebox">
          <Qr text={code} />
          <output class="code" aria-label={t("common.recoveryCode")}>{code}</output>
          <button class="btn tonal" onclick={copy}>{t(copied ? "setup.copied" : "common.copy")}</button>
        </div>
        <label class="check"><input type="checkbox" bind:checked={saved} /> {t("setup.saved")}</label>
      {:else if mode === "connect" && provider && needsClient}
        {const p = $derived(provider)}
        <h1 id="setup-title">{t(p === "google" ? "clientSetup.titleGoogle" : "clientSetup.titleOutlook")}</h1>
        <p>{t(p === "google" ? "clientSetup.whyGoogle" : "clientSetup.whyOutlook")}</p>
        <ol>
          <li>
            {t(p === "google" ? "clientSetup.step1Google" : "clientSetup.step1Outlook")}
            <button class="link" onclick={() => openGuide(p)}>{t("clientSetup.guide")}</button>
          </li>
          <li>{t(p === "google" ? "clientSetup.step2Google" : "clientSetup.step2Outlook")}</li>
        </ol>
        <p class="small">{t(p === "google" ? "clientSetup.folderGoogle" : "clientSetup.folderOutlook", { dir })}</p>
      {:else if mode === "connect"}
        <h1 id="setup-title">{t("setup.connectTitle")}</h1>
        <p>{t("setup.connectWhy")}</p>
        {#each ["google", "outlook"] as const as p (p)}
          <button class="btn tonal big" onclick={() => connect(p)} disabled={busy} aria-busy={waiting && provider === p}>
            <Icon name="calendarAdd" size={22} />
            <span>{t(p === "google" ? "setup.connectGoogle" : "setup.connectOutlook")}<small>{t(p === "google" ? "setup.connectGoogleHint" : "setup.connectOutlookHint")}</small></span>
          </button>
        {/each}
        {#if waiting}<p class="small" role="status">{t("setup.connectWaiting")}</p>{:else}<p class="small">{t("setup.laterHint")}</p>{/if}
      {:else if mode === "hours"}
        <h1 id="setup-title">{t("setup.hoursTitle")}</h1>
        <p>{t("setup.hoursText")}</p>
        <FocusHours value={hours} onChange={(next) => (hours = next)} />
      {:else}
        <h1 id="setup-title">{t("setup.firstTitle")}</h1>
        <p>{t("setup.firstText")}</p>
        <input class="first" placeholder={t("setup.firstPlaceholder")} aria-label={t("setup.firstLabel")} bind:value={task} maxlength="200" />
        <div class="line" role="radiogroup" aria-label={t("task.effort")}>
          {#each [30, 60, 120] as d (d)}
            <button class={["option", { on: duration === d }]} role="radio" aria-checked={duration === d} onclick={() => (duration = d)}>{fmtMinutes(d)}</button>
          {/each}
        </div>
        <label class="ring"><span>{t("device.ring")}<small>{t("device.ringHint")}</small></span><input type="checkbox" class="switch" bind:checked={rings} /></label>
      {/if}
      {#if error}<div class="error" role="alert">{error}</div>{/if}
    </div>

    <footer>
      {#if mode === "choose"}
        <button class="btn primary go" onclick={create} disabled={busy}>{t("setup.new")}</button>
        <button class="btn text go" onclick={() => ((fresh = false), (mode = "join"))} disabled={busy}>{t("setup.join")}</button>
      {:else if mode === "join"}
        <button class="btn text go" onclick={() => (mode = "choose")}>{t("setup.back")}</button>
        <button class="btn primary go" onclick={() => join(input)} disabled={busy || !input.trim()}>{t("setup.connect")}</button>
      {:else if mode === "code"}
        <span></span>
        <button class="btn primary go" onclick={toConnect} disabled={!saved}>{t("setup.continue")}</button>
      {:else if mode === "connect" && provider && needsClient}
        {const p = $derived(provider)}
        <button class="btn text go" onclick={() => ((needsClient = false), (provider = null), (error = ""))}>{t("setup.back")}</button>
        <span class="space"></span>
        <button class="btn text go" onclick={() => connect(p)} disabled={busy}>{t("setup.retry")}</button>
        <label class="btn primary go">
          {t("clientSetup.pick")}
          <input type="file" accept={jsonAccept()} hidden onchange={pickClient} />
        </label>
      {:else if mode === "connect"}
        <span></span>
        <button class="btn text go" onclick={toFirst} disabled={waiting}>{t("setup.later")}</button>
      {:else if mode === "hours"}
        <span></span>
        <button class="btn primary go" onclick={saveHours} disabled={busy}>{t("setup.continue")}</button>
      {:else}
        <span></span>
        <button class="btn primary go" onclick={finish} disabled={busy}>{t("setup.open")}</button>
      {/if}
    </footer>
  </section>
  <SetupPicture chaos={mode === "choose"} connected={mode === "hours" || mode === "first"} {hours} />
</div>

<style>
  .setup {
    height: 100%;
    display: flex;
    background: var(--surface);
    overflow: hidden;
  }
  .side {
    flex: 1 1 50%;
    min-width: 0;
    display: flex;
    flex-direction: column;
    padding: 36px clamp(20px, 5vw, 72px);
    font-size: 16px;
    overflow-y: auto;
  }
  header {
    flex: none;
    display: flex;
    align-items: center;
    gap: 12px;
  }
  header img {
    width: 36px;
    height: 36px;
  }
  header span {
    flex: 1;
    font-size: 21px;
    font-weight: 600;
    letter-spacing: -0.3px;
  }
  header small {
    font-size: 14px;
    font-weight: 600;
    color: var(--text-soft);
  }
  .dots {
    flex: none;
    display: flex;
    gap: 6px;
    margin-top: 18px;
  }
  .dots i {
    flex: 1;
    max-width: 80px;
    height: 4px;
    border-radius: 2px;
    background: var(--bg-hover);
  }
  .dots .on {
    background: var(--accent);
  }
  .body {
    flex: 1;
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 16px;
    padding: 24px 0;
    max-width: 480px;
  }
  h1 {
    margin: 0;
    font-size: 40px;
    font-weight: 600;
    letter-spacing: -0.025em;
    line-height: 1.1;
    text-wrap: balance;
  }
  .welcome h1 {
    font-size: 64px;
    letter-spacing: -0.03em;
    line-height: 1.02;
  }
  p {
    margin: 0;
    font-size: 17px;
    line-height: 1.5;
    color: var(--text-soft);
    text-wrap: pretty;
  }
  p strong {
    color: var(--text);
  }
  p.small {
    font-size: 14px;
  }
  .big {
    min-height: 60px;
    border-radius: 18px;
    font-size: 16px;
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 10px 22px;
    text-align: left;
  }
  .big small,
  .ring small {
    display: block;
    font-size: 13px;
    font-weight: 400;
    line-height: 1.4;
  }
  .ring small {
    color: var(--text-soft);
  }
  label {
    font-weight: 600;
  }
  textarea,
  .code {
    font: 600 16px/1.6 ui-monospace, "SF Mono", Menlo, monospace;
  }
  .codebox {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 14px;
    background: var(--bg-hover);
    border-radius: 20px;
    padding: 18px 20px;
  }
  .code {
    overflow-wrap: anywhere;
    user-select: text;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 44px;
  }
  .check input {
    width: 20px;
    height: 20px;
    margin: 0;
  }
  ol {
    margin: 0;
    padding-left: 20px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    font-size: 15px;
    line-height: 1.5;
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    color: var(--accent);
    text-decoration: underline;
  }
  .first {
    min-height: 56px;
    border-radius: 18px;
    padding: 0 18px;
    font-size: 17px;
  }
  .line {
    display: flex;
    gap: 8px;
  }
  .line .option {
    min-height: 48px;
  }
  .ring {
    display: flex;
    align-items: center;
    gap: 16px;
  }
  .ring span {
    flex: 1;
  }
  footer {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .space {
    flex: 1;
  }
  .go {
    min-height: 52px;
    padding: 0 28px;
    border-radius: 26px;
    font-size: 16px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }
  .go.text {
    padding: 0 16px;
  }
  .welcome + footer {
    justify-content: flex-start;
  }
  .error {
    background: var(--danger-soft);
    color: var(--danger);
    border-radius: var(--radius);
    padding: 10px 14px;
    font-size: 14px;
  }
  @media (max-width: 900px) {
    .setup {
      flex-direction: column-reverse;
      overflow-y: auto;
    }
    .side {
      flex: 1 0 auto;
      padding: 20px 20px 22px;
      overflow: visible;
    }
    .body {
      justify-content: flex-start;
      padding: 18px 0;
    }
    h1 {
      font-size: 28px;
    }
    .welcome h1 {
      font-size: 42px;
    }
    p {
      font-size: 16px;
    }
    .welcome + footer {
      flex-direction: column;
      align-items: stretch;
    }
  }
</style>
