<script lang="ts">
  import { onMount, type Component } from "svelte";
  import { api, asAppError, type AppInfo } from "../lib/api";
  import { departure } from "../lib/departure.svelte";
  import { feed } from "../lib/feed.svelte";
  import { errorMessage, format, msg } from "../lib/i18n";
  import { theme, type ThemeChoice } from "../lib/theme.svelte";
  import { update } from "../lib/update.svelte";

  let info = $state<AppInfo | null>(null);
  // The demo panel exists in a debug build only: this import is dead code in a release.
  let DemoPanel = $state<Component | null>(null);
  if (import.meta.env.DEV) {
    void import("../lib/DemoPanel.svelte").then((m) => (DemoPanel = m.default));
  }
  let shortcut = $state("");
  let shortcutError = $state<string | null>(null);
  /** The setting of this PC: history transfers wait while the connection is metered (kept by the core). */
  let deferOnMetered = $state(false);

  /** The diagnostic report once generated, shown as it is copied and saved: no content, no name (the core builds it so). */
  let report = $state<string | null>(null);
  let generating = $state(false);

  const THEMES: ThemeChoice[] = ["system", "light", "dark"];

  async function generateReport() {
    generating = true;
    try {
      report = await api.diagnosticReport();
    } catch {
      report = null;
      feed.say(msg.diagnostic.failed, "error");
    } finally {
      generating = false;
    }
  }

  async function copyReport() {
    if (report === null) return;
    try {
      await navigator.clipboard.writeText(report);
      feed.say(msg.diagnostic.copied);
    } catch {
      feed.say(errorMessage("error.clipboard"), "error");
    }
  }

  async function saveReport() {
    // Built again on the Rust side and written where the user chooses: false when the dialog was closed.
    const saved = await feed.run(() => api.saveDiagnosticReport());
    if (saved) feed.say(msg.diagnostic.saved);
  }

  async function load() {
    try {
      info = await api.appInfo();
      shortcut = info.settings.shortcut;
    } catch (e) {
      feed.fail(e);
    }
  }

  async function loadMetered() {
    try {
      deferOnMetered = await api.deferTransfersOnMetered();
    } catch {
      // Not readable (storage error): the box stays off, and a click says why it failed.
    }
  }

  async function setDeferOnMetered(defer: boolean) {
    deferOnMetered = defer;
    if (!(await feed.run(() => api.setDeferTransfersOnMetered(defer)))) await loadMetered();
  }

  onMount(() => {
    void load();
  });

  // Read again on the way out of the demo: the value is the one of the real space's store.
  $effect(() => {
    if (!feed.demo) void loadMetered();
  });

  // The sentence under the update setting: where the self-update is. (`Overlays` keeps `update` fresh.)
  const updateLine = $derived.by(() => {
    const v = update.view;
    if (!v) return "";
    switch (v.phase) {
      case "checking":
        return msg.update.checking;
      case "available":
        return format(msg.update.downloading, { version: v.version });
      case "downloading":
        return v.percent === null
          ? format(msg.update.downloading, { version: v.version })
          : format(msg.update.downloadingPercent, { version: v.version, percent: v.percent });
      case "ready":
        return format(msg.update.ready, { version: v.version });
      case "installing":
        return msg.update.installing;
      case "idle":
        return v.lastCheck === "upToDate"
          ? msg.update.upToDate
          : v.lastCheck === "failed"
            ? msg.update.checkFailed
            : "";
    }
  });

  async function apply<T>(action: () => Promise<T>) {
    if (await feed.run(action)) await load();
  }

  async function saveShortcut() {
    shortcutError = null;
    try {
      const s = await api.setShortcut(shortcut);
      feed.say(format(msg.settings.shortcutSaved, { shortcut: s }));
      await load();
    } catch (e) {
      shortcutError = errorMessage(asAppError(e));
    }
  }
</script>

{#if info}
  <section class="panel scroll">
    <div class="inner">
    <h1 class="wide">{msg.settings.title}</h1>

    <div class="group">
      <div class="field">
        <span id="theme-label" class="label">{msg.settings.theme}</span>
        <div class="row themes" role="radiogroup" aria-labelledby="theme-label">
          {#each THEMES as c (c)}
            <button
              class="chip"
              role="radio"
              aria-checked={theme.choice === c}
              onclick={() => theme.set(c)}>{msg.settings.themes[c]}</button
            >
          {/each}
        </div>
        <span class="muted small">{msg.settings.themeHelp}</span>
      </div>
    </div>

    <div class="group">
      <div class="field">
        <label class="label" for="shortcut">{msg.settings.shortcut}</label>
        <div class="row">
          <input
            id="shortcut"
            type="text"
            class="mono"
            bind:value={shortcut}
            onkeydown={(e) => e.key === "Enter" && saveShortcut()}
          />
          <button onclick={saveShortcut} disabled={shortcut === info.settings.shortcut}>
            {msg.settings.shortcutApply}
          </button>
        </div>
        <span class="muted small">{msg.settings.shortcutHelp}</span>
        {#if shortcutError}<span class="error small" role="alert">{shortcutError}</span>{/if}
        {#if !info.shortcutRegistered}<span class="error small">{msg.settings.shortcutNotRegistered}</span>{/if}
      </div>

      <label class="check">
        <input
          type="checkbox"
          checked={info.settings.autostart}
          onchange={(e) => apply(() => api.setAutostart(e.currentTarget.checked))}
        />
        {msg.settings.autostart}
      </label>

      <label class="check">
        <input
          type="checkbox"
          checked={info.settings.notifications}
          onchange={(e) => apply(() => api.setNotifications(e.currentTarget.checked))}
        />
        {msg.settings.notifications}
      </label>
    </div>

    <div class="group">
      <div class="field">
        <span class="label">{msg.settings.downloadDir}</span>
        <div class="row">
          <span class="grow selectable ellipsis mono dir">
            {info.settings.downloadDir ?? msg.settings.downloadDirDefault}
          </span>
          {#if !info.settings.downloadDir}
            <span class="muted small tag">{msg.settings.downloadDirIsDefault}</span>
          {/if}
          <button onclick={() => apply(() => api.chooseDownloadDir())}>{msg.settings.choose}</button>
          {#if info.settings.downloadDir}
            <button class="ghost" onclick={() => apply(() => api.chooseDownloadDir(true))}>
              {msg.settings.reset}
            </button>
          {/if}
        </div>
      </div>
    </div>

    <div class="group">
      <div class="field">
        <span class="label">{msg.update.title}</span>
        {#if update.view && !update.view.configured}
          <span class="muted small">{msg.update.unavailable}</span>
        {:else}
          <span class="muted small">{msg.update.help}</span>
        {/if}
      </div>
      {#if update.view?.configured}
        <label class="check">
          <input
            type="checkbox"
            checked={update.view.enabled}
            onchange={(e) => void update.setEnabled(e.currentTarget.checked)}
          />
          {msg.update.auto}
        </label>
        <div class="row">
          <span class="grow muted small" role="status">{updateLine}</span>
          {#if update.view.phase === "ready"}
            <button onclick={() => void update.install()}>{msg.update.install}</button>
          {:else}
            <button
              disabled={update.checking || update.view.phase !== "idle"}
              onclick={() => void update.checkNow()}
            >
              {msg.update.checkNow}
            </button>
          {/if}
        </div>
      {/if}
    </div>

    <!-- Not in the demo: its space has no transfer, and the setting would land in the demo's store. -->
    {#if !feed.demo}
      <div class="group">
        <div class="field">
          <span class="label">{msg.settings.meteredTitle}</span>
          <span class="muted small">{msg.settings.meteredHelp}</span>
        </div>
        <label class="check">
          <input
            type="checkbox"
            checked={deferOnMetered}
            onchange={(e) => void setDeferOnMetered(e.currentTarget.checked)}
          />
          {msg.settings.meteredDefer}
        </label>
      </div>
    {/if}

    <!-- Not in the demo: its numbers would mean nothing (the report would be the demo's). -->
    {#if !feed.demo}
      <div class="group">
        <div class="field">
          <span class="label">{msg.diagnostic.title}</span>
          <span class="muted small">{msg.diagnostic.intro}</span>
        </div>
        {#if report !== null}
          <textarea class="report mono" readonly rows="8" aria-label={msg.diagnostic.title} value={report}></textarea>
          <div class="row">
            <button onclick={() => void copyReport()}>{msg.card.copy}</button>
            <button onclick={() => void saveReport()}>{msg.diagnostic.save}</button>
          </div>
        {:else}
          <div class="row">
            <button disabled={generating} onclick={() => void generateReport()}>{msg.diagnostic.generate}</button>
          </div>
        {/if}
      </div>
    {/if}

    <div class="group">
      <div class="field">
        <span class="label">{msg.cli.title}</span>
        <span class="muted small">{msg.cli.help}</span>
      </div>
      <label class="check">
        <input
          type="checkbox"
          checked={info.settings.cliEnabled}
          onchange={(e) => apply(() => api.setCliEnabled(e.currentTarget.checked))}
        />
        {msg.cli.allow}
      </label>
      {#if info.settings.cliEnabled && !info.cliListening}
        <span class="error small" role="alert">{msg.cli.notListening}</span>
      {:else if info.settings.cliEnabled && !info.cliOnPath}
        <span class="error small" role="alert">{msg.cli.notOnPath}</span>
      {:else if info.settings.cliEnabled}
        <span class="muted small">{msg.cli.newTerminal}</span>
      {/if}
    </div>

    {#if feed.status?.paired}
      <div class="group">
        <div class="field">
          <span class="label">{msg.departure.sectionTitle}</span>
          <span class="muted small">{msg.departure.sectionHelp}</span>
          {#if !departure.available}
            <span class="muted small">{msg.departure.unavailable}</span>
          {/if}
        </div>
        <div class="row">
          <button
            class="danger"
            disabled={!departure.available ||
              departure.snap?.departure != null ||
              (departure.snap?.working ?? false)}
            onclick={() => void departure.openLeave()}
          >
            {msg.departure.leave}
          </button>
        </div>
      </div>
    {/if}

    {#if import.meta.env.DEV && info.demo && DemoPanel}
      <div class="wide"><DemoPanel /></div>
    {/if}

    <footer class="row wide">
      <span class="muted small grow">{format(msg.settings.about, { version: info.version })}</span>
      <button class="danger" onclick={() => api.quitApp()}>{msg.settings.quit}</button>
    </footer>
    </div>
  </section>
{/if}

<style>
  /* The section scrolls over the whole width (its scrollbar sits at the window edge); the
     content is a responsive grid: one column in a narrow window, as many as fit when wide. */
  .inner {
    width: 100%;
    max-width: 1000px;
    margin: 0 auto;
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(100%, 340px), 1fr));
    align-items: start;
    gap: var(--space-4);
  }
  .wide {
    grid-column: 1 / -1;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding: var(--space-4);
    background: var(--surface);
    border: var(--border-width) solid var(--border);
    border-radius: var(--radius-md);
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .label {
    font-weight: 500;
    font-size: var(--fs-label);
  }
  .themes {
    gap: var(--space-2);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    cursor: pointer;
  }
  .error {
    color: var(--error);
  }
  .dir {
    font-size: 13px;
  }
  .report {
    width: 100%;
    resize: vertical;
    font-size: 12px;
  }
  /* "Par défaut" is a status, not part of the path: not selectable, never shrunk by the ellipsis. */
  .tag {
    flex: none;
    user-select: none;
  }
</style>
