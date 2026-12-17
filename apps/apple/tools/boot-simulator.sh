#!/usr/bin/env bash
# Boots an iOS simulator and waits until it is ready, with a time limit and a second attempt.
# `simctl` has no limit of its own: on a CI runner a boot that never ends would use up the whole job.
#
# Usage: boot-simulator.sh <udid> [seconds per attempt, default 360]
# On the CI runners a normal boot takes between 1 min 20 s and 4 min 35 s (December 2026).
set -euo pipefail
udid="${1:?usage: boot-simulator.sh <udid> [seconds per attempt]}"
limit="${2:-360}"
attempts=2

# Runs a command, and stops it after the given number of seconds (macOS has no `timeout`).
limited() {
  local seconds="$1" pid deadline
  shift
  "$@" &
  pid=$!
  deadline=$((SECONDS + seconds))
  while kill -0 "$pid" 2>/dev/null; do
    if [ "$SECONDS" -ge "$deadline" ]; then
      kill -9 "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
      return 124
    fi
    sleep 1
  done
  wait "$pid"
}

for attempt in $(seq 1 "$attempts"); do
  started=$SECONDS
  # `-b` boots the simulator if needed: no separate `simctl boot`, which can block as well.
  if limited "$limit" xcrun simctl bootstatus "$udid" -b; then
    echo "Simulator ready after $((SECONDS - started)) s (attempt $attempt)."
    exit 0
  fi
  echo "::warning title=Simulator::Boot attempt $attempt of $attempts failed or went over $limit s."
  if [ "$attempt" -lt "$attempts" ]; then
    limited 60 xcrun simctl shutdown "$udid" || true
    # The service behind `simctl`; the system starts it again on the next call.
    killall -9 com.apple.CoreSimulator.CoreSimulatorService 2>/dev/null || true
  fi
done
echo "::error title=Simulator::The simulator did not boot. This comes from the runner, not from the code: run the job again."
exit 1
