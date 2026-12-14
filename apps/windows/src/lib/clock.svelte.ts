import { createSubscriber } from "svelte/reactivity";

/**
 * A shared, reactive clock for countdowns ("expire dans 2 heures") and day-boundary timestamps
 * ("14:30" → "Hier"). `Date.now()` alone is not reactive: a card that reads it keeps showing the
 * value of its last render.
 *
 * - Countdowns call `clock.subscribe()` from an `$effect` (it returns the cleanup) and read
 *   `clock.now`; the 15 s interval only runs while at least one reader is subscribed.
 * - Day-boundary timestamps simply read `clock.day` (midnight of the current local day): a single
 *   `setTimeout` is armed for the next local midnight (0 wakeups during the day, 1 per 24 h) while
 *   at least one reactive reader is mounted, and re-synced on focus/visibility after system sleep.
 */
const TICK_MS = 15_000;

let now = $state(Date.now());
let readers = 0;
let timer: ReturnType<typeof setInterval> | undefined;

function refresh(): void {
  now = Date.now();
}

function startOfToday(at = Date.now()): number {
  const d = new Date(at);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

function msUntilNextMidnight(at = Date.now()): number {
  const d = new Date(at);
  const next = new Date(d.getFullYear(), d.getMonth(), d.getDate() + 1).getTime();
  return Math.max(50, next - at + 50);
}

let observedDay = startOfToday();

const subscribeDay = createSubscriber((update) => {
  let dayTimer: ReturnType<typeof setTimeout> | undefined;

  const schedule = () => {
    clearTimeout(dayTimer);
    dayTimer = setTimeout(() => {
      dayTimer = undefined;
      sync();
    }, msUntilNextMidnight());
  };

  const sync = () => {
    const today = startOfToday();
    if (today !== observedDay) {
      observedDay = today;
      update();
    }
    schedule();
  };

  const onVisibility = () => {
    if (!document.hidden) sync();
  };

  sync();
  document.addEventListener("visibilitychange", onVisibility);
  window.addEventListener("focus", sync);

  return () => {
    clearTimeout(dayTimer);
    dayTimer = undefined;
    document.removeEventListener("visibilitychange", onVisibility);
    window.removeEventListener("focus", sync);
  };
});

export const clock = {
  get now(): number {
    return now;
  },
  get day(): number {
    subscribeDay();
    const today = startOfToday();
    observedDay = today;
    return today;
  },
  subscribe(): () => void {
    readers += 1;
    // Catch up at once: the previous reader may have left a long time ago.
    refresh();
    if (readers === 1) {
      timer = setInterval(refresh, TICK_MS);
      // A suspended window or machine does not run timers: re-read when it comes back.
      document.addEventListener("visibilitychange", refresh);
      window.addEventListener("focus", refresh);
    }
    let done = false;
    return () => {
      if (done) return;
      done = true;
      readers -= 1;
      if (readers === 0) {
        clearInterval(timer);
        timer = undefined;
        document.removeEventListener("visibilitychange", refresh);
        window.removeEventListener("focus", refresh);
      }
    };
  },
};
