// The self-update of the app, as the windows see it: the state read from Rust (`updater.rs`) and the
// clicks sent back. Whether a version is looked for, downloaded or installed is decided in Rust; the
// page only shows it. Nothing is installed without the click on "Installer et redémarrer".

import { api, events, type UpdateView } from "./api";
import { feed } from "./feed.svelte";

class Update {
  view = $state<UpdateView | null>(null);
  /** "Rechercher des mises à jour" is running (a manual check, which includes the download). */
  checking = $state(false);

  /** The banner: a ready version the person has not put off. */
  banner = $derived(this.view?.banner === true);
  /** The one-time suggestion to turn the automatic check on. */
  prompt = $derived(this.view?.prompt === true);

  async refresh(): Promise<void> {
    try {
      this.view = await api.updateState();
    } catch {
      // Keep what is shown: updates are never worth an error in the window.
    }
  }

  async checkNow(): Promise<void> {
    this.checking = true;
    try {
      this.view = await api.updateCheckNow();
    } catch {
      // The line of the settings says "couldn't check" (a failure is quiet).
      await this.refresh();
    } finally {
      this.checking = false;
    }
  }

  /** "Installer et redémarrer". On success the app exits, so this only comes back with an error. */
  async install(): Promise<void> {
    try {
      await api.updateInstall();
    } catch (e) {
      feed.fail(e);
    }
    await this.refresh();
  }

  async later(): Promise<void> {
    try {
      await api.updateDismiss();
    } catch {
      // nothing to say
    }
    await this.refresh();
  }

  /** The one-time suggestion: "Activer" (true) or "Pas maintenant" (false). Answered either way. */
  async answerPrompt(enable: boolean): Promise<void> {
    await feed.run(() => api.updatePromptAnswer(enable));
    await this.refresh();
  }

  async setEnabled(enabled: boolean): Promise<void> {
    await feed.run(() => api.setUpdateCheck(enabled));
    await this.refresh();
  }

  /** Subscribes to the changes pushed by Rust. Returns the cleanup function. */
  async start(): Promise<() => void> {
    // Whether the suggestion may show depends on the space (paired, demo) and the welcome, which
    // Rust does not announce here: read again when the popover comes up.
    const unlisten = await Promise.all([
      events.updateChanged((view) => (this.view = view)),
      events.popoverShown(() => void this.refresh()),
    ]);
    await this.refresh();
    return () => unlisten.forEach((u) => u());
  }
}

export const update = new Update();
