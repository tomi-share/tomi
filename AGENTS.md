# AGENTS.md — Tomi

Technical conventions for anyone (human or automated tool) working on this repository.
Contribution workflow: see [CONTRIBUTING.md](CONTRIBUTING.md). Feature status per platform:
[docs/FEATURES.md](docs/FEATURES.md) (update it in the same commit as any behavior change).

## The product

**Tomi** is end-to-end encrypted sharing between the devices of **one person** (markdown, passwords/secrets, links).
A **blind** store-and-forward relay routes opaque, signed envelopes. Single-user by design: a contact is another person's own
space, never a recipient inside one (rule 2).

Monorepo:

- `crates/core` (`tomi-core`) — protocol, crypto, format, runtime (SQLite persistence, network, UniFFI bindings).
- `crates/cli` (`tomi-cli`) — the `tomi` command line (Windows only: sends to the running Windows app over a local pipe).
- `crates/cli-protocol` (`tomi-cli-protocol`) — the wire contract between that tool and the Windows app, shared by both.
- `apps/relay` (`tomi-relay`) — the blind HTTP relay.
- `apps/android` — Kotlin / Jetpack Compose (Material 3), real core through UniFFI; a fake core exists for tests only.
- `apps/windows` — Tauri + Svelte.
- `apps/apple` — SwiftUI (iOS and macOS), real core through UniFFI (`TomiCore`). The Mac app is the `TomiMac` target of
  the same project: same screens, a menu bar app (`docs/macos-app.md`). Push for iPhone (APNs; written, not in
  service yet): `docs/push-apns.md`.
- `spec/` — normative specification (`format-v1.md`, `api-v1.md`, `pairing-v1.md`, pin and archive contracts) and frozen
  test vectors in `spec/vectors/`.
- `design/` — brand guidelines and assets. `infra/` — deployment guide and templates. `docs/` — design notes.

Identifiers: application id `eu.shaffe.tomi`, URL scheme `tomi-share://`.

## Golden rules

1. **The relay is blind.** It never decrypts anything and sees no content or key. It handles opaque bytes, verifies
   signatures and routes. Never make it read a content or a state.
2. **Single user in v1.** No ACLs, no effective recipient, one space key shared by all devices. The `audience` field and
   a `key_epoch` range are RESERVED with no cryptographic effect (see `docs/protocol-extensibility.md`). Never claim
   that a "recipient" protects anything. **Contacts** are a relation between two single-person spaces
   (`spec/contacts-v1.md`): an item is never addressed to a recipient inside a space, and a contact can only deposit an
   offer that the recipient accepts and re-imports as an ordinary item of the recipient's own space.
3. **Secrets are sacred.** The title of a hidden secret is encrypted and kept out of the wire format and search. No
   secret content in clear at rest (SQLite, WAL, files), in logs, in notifications, or in an unprotected clipboard. System
   sharing of a secret only after biometric confirmation. Known trade-off: attachments of a secret are decrypted into
   `files/cache/` to be opened; this clear copy stays until the app goes to the background or the next start (then it is
   wiped). Precisely: on Android the purge runs 60 s after the app goes to the background (a grace so that "Open with" and
   sharing can finish), the core purges again when it opens at the next start, and if the process dies inside those 60 s the
   copy stays until that next start; on Windows it is purged 1 min after the last Tomi window stops being in use, on exit and
   at the next start. Do not extend these delays, do not hide that the copy exists and do not add any other clear copy. See
   `docs/threat-model.md`. The files offered to a contact (hidden ones too) wait in `offer-staging/` until the job hands
   them to the core, 24 h at most, but **sealed** under the key of the device (Android Keystore, Apple Keychain), names and
   manifest included: that is not a clear copy. They are opened only for the call to the core and deleted right after;
   Windows stages nothing of its own for them.
4. **Format compatibility.** Changes are ADDITIVE (optional field ignored by older readers, tolerated new type, new
   crypto label) without touching the format. A breaking change means a new `format` / new `vN/` vector directory.
   The frozen vectors in `spec/vectors/` never change; if code and vectors disagree, the vectors win.

## Product decisions already applied to core and spec

- **No expiry by default** ("Never"), secrets included. Options: Never, After reading (hidden items only), 1 h, 1 d,
  7 d, 30 d.
- **History transfer** when pairing: sealed for the new device, EVERYTHING included (secrets and files), no checkboxes,
  a single yes/no choice.
- **Pin**: part of the protocol, shared, encrypted (the relay only sees a random `event_id`), last-writer-wins, does not
  prevent relay purge, bounded by `at_ms <= 2^53-1`.
- **Cleanup of old items** (`format-v1.md` §8.8.6): a per-device setting, off by default in the core, that deletes the
  local copy only. "Keep" is the pin. Pinned, archived, hidden, expiring, unsent and unreadable items are never taken,
  and nothing goes until 7 days after the app has shown its notice.
- **Hidden title**; no multi-person ACLs in v1 (future direction: one space per person + groups).
- **Format detection (Markdown vs HTML).** Each platform detects the format of pasted or shared text itself
  (`apps/windows/src-tauri/src/detect.rs`, `ContentDetectors.kt`, `ContentDetectors.swift`): keep the three aligned, and
  mirror any new case in the three test suites. Markdown is detected widely: one sign is enough (heading, list line,
  quote, table, emphasis, strike, inline code, link, fence), and the three files hold the same patterns in the same
  order. The renderers go with it: a line break of the source is a line break of the rendering, and a link written bare
  can be opened, in Markdown and in plain text. An HTML flavour (clipboard or share) is kept only if it carries formatting
  tags (links, emphasis, headings, lists, tables, code...); wrappers (`<meta><span>`) are dropped, and layout-only HTML
  (`div`/`p`/`br`) never outranks Markdown syntax in the plain text. An item declared Markdown is sent without its HTML
  flavour: receivers preview the HTML first and would show the raw `# Title` / `- item` laid out as HTML.

## What goes in the core, what stays in the apps

- **In `tomi-core`: whatever must behave bit for bit the same on every device, or whose disagreement would lose, corrupt
  or leak data.** The protocol and the wire format (`format.rs`, `envelope.rs`, `spec/`), crypto and keys, pairing,
  persistence and sync (SQLite, relay client, outbox), and the semantics of the stored state (pin, archive, tombstones,
  expiry as enforced, read policy, history transfer). Validation of what is stored or sent (limits, signatures) belongs
  here too: an app must not be the only thing refusing an invalid item.
- **In the apps: everything that depends on the OS or the screen, or that is only a hint.** UI, rendering (three engines,
  same rules), system integration (clipboard, share sheet and intents, notifications, biometrics, file pickers), and the
  heuristics on what the user brings in: content detection (link, Markdown, HTML flavour), "looks like a secret", the expiry
  choices offered, title-and-link splitting. These are display or input suggestions (`source_format` is a hint, the secret
  box is pre-checked and editable), never a restriction, and each platform reads different system inputs.
- **Duplicated on purpose, so kept aligned.** The app-side heuristics exist once per platform (Rust in `apps/windows`,
  Kotlin in `apps/android`, Swift in `apps/apple/Packages/TomiKit`). A change to one is made in the three in the same
  commit (or the commit says which platform is left, and why), with the same cases in the three test suites. Do not
  extract one into the core without a decision of the owner: it costs UniFFI bindings and a validation on all three
  platforms. If you do, the function must stay pure, and the new dependencies (e.g. `regex`, `url`) go behind a feature so
  that the relay, which uses `tomi-core` with `default-features = false`, does not pull them.
- **When in doubt, ask where a bug would be worst.** If two devices disagreeing makes an item unreadable, wrong or
  unsafe, it is core. If it only changes how something is shown or suggested, it is app-side.

## UI conventions

- Android: Material 3 Expressive with a floating toolbar at the bottom (`material3` 1.5.0-alpha, so the API may move). Brand
  tokens in `design/tomi/tokens.json`, light and dark. The identity colors (night `#24324A`, sun `#FFC85C`) are reserved for
  the symbol. No circular-arrow icon and no spinner next to the logo (brand guidelines §6.3).
- iOS: native Liquid Glass (iOS 26+) for the floating bar and controls — a design of its own, not an imitation of Android.
  Behavior and content stay aligned with Android; any deliberate difference is recorded in `docs/FEATURES.md`.
- macOS: a **menu bar app**. The icon next to the clock opens the feed in a popover; the full window opens on demand (the
  Dock icon exists only while it is open). Screens and rules are those of iOS: the same files of `apps/apple/Tomi`
  compile for both, what is specific to the Mac lives in `apps/apple/TomiMac`. A shared screen is not duplicated for the
  Mac: `#if os(macOS)` in the file, or a common name in `Tomi/Common/Platform.swift`. A screen change is checked on
  **both** platforms. Every button or menu a screen puts in `.toolbar` carries `barControl()`, and the content of a
  pushed screen carries `screenControls()` (`apps/apple/README.md`); without them the bar buttons shrink to their
  symbol. To look at the Mac app without taking over the session of the person at the Mac, use the `tomi-share://debug-…`
  tools and the off-screen launch (`apps/apple/README.md`, "macOS app"): never simulated keystrokes or clicks on their
  desktop. Any deliberate difference with iOS is recorded in `docs/FEATURES.md` (macOS column).
- UI strings follow the language of the device; English is the reference and the fallback (`res/values/strings.xml`,
  `Localizable.xcstrings` generated from it, `apps/windows/src/lib/i18n/`). How to add a language: `docs/LOCALIZATION.md`.
  Code, comments and documentation are in English.

## Build and checks

- **Rust** (before any core change): `cargo check --workspace`, `cargo test --workspace`,
  `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`. The frozen vectors must stay
  "unchanged": `cargo run -p tomi-core --example gen_spec_vectors -- spec/vectors/v1` and
  `cargo run -p tomi-core --example gen_pairing_vectors -- spec/vectors/pairing-v1`.
- The relay must depend on `tomi-core` with `default-features = false` (otherwise SQLite/rustls/uniffi are duplicated).
- **Android**: `cd apps/android && ./gradlew assembleDebug testDebugUnitTest lintDebug verifyFossIsGoogleFree` (look for `BUILD SUCCESSFUL`).
  There are two flavors, `foss` (UnifiedPush, no Google services library) and `play` (adds FCM), both published in every release: these tasks cover both
  (`docs/push-android.md`).
- **Windows**: in `apps/windows/src-tauri`: `cargo check` and `cargo test`; in `apps/windows`: `npm run check`.
- **iOS**: Swift packages under `apps/apple/Packages`; the app project is generated with XcodeGen from `apps/apple/project.yml`.
- **Apple generated files** (`Localizable.xcstrings`, the two `InfoPlist.xcstrings`, `TomiTokens.swift`) are derived, and CI
  ("Apple (generated files up to date)") fails when they are stale. So **any change to a `strings.xml` of
  `apps/android/app/src/main/res/` (`values/` or a translation, `values-fr/`...),
  a file of `apps/apple/tools/strings-apple/` or `design/tomi/tokens.json` must ship in the same commit as the regenerated files**,
  even for an Android-only change. Regenerate with `just apple-project` (or `python3 -I apps/apple/tools/strings-from-android.py`
  and `tokens-to-swift.py` from `apps/apple`). With no working Python (e.g. the Windows Store stub), edit the catalog by hand
  exactly as the script would (keys sorted, `"extractionState" : "manual"`, `fr` unit `translated`; write `%1$@` in `ios_` keys,
  never `%1$s`), then check that `git diff` shows only that entry. Run this check before every push that touches those sources.
- CI builds and release publishing: see `docs/DEV.md` and `.github/workflows/`.
- **Releases** (details and the failure modes in `docs/RELEASES.md`, "How the release pipeline works"):
  - GitHub's *immutable releases* setting is on: a published release can never gain, lose or change an asset, and its tag can
    never be reused. So no `--clobber` and no rolling tag: create the release as a draft, attach everything, check it, then publish.
    Development builds get a new tag per run (`android-dev-<run>`, `windows-dev-<run>`, the last three are kept).
  - Android and Windows share **one version number and one release**, tagged `vX.Y.Z` or, for a beta, `vX.Y.Z-beta.N`
    (`release-apps.yml`); the relay is `relay-vX.Y.Z`. A manual run can build only one app and carries the other file over from the previous release. macOS is not in
    the release (it cannot be signed in CI yet); keep `MARKETING_VERSION` in `apps/apple/Config/Base.xcconfig` at the same number by hand.
  - GitHub's "Latest" badge belongs to the app release only (a beta of the apps included: it is not marked as a pre-release,
    or `releases/latest` would stay behind). Any other release workflow creates its releases with
    `--latest=false`, and nothing in the repository links to `releases/latest` for something that is not the apps.
  - Changing a release workflow or `.github/scripts/check-release-version.sh` / `release-notes.sh` means updating
    `docs/RELEASES.md` in the same commit.

## Git hygiene

- Make coherent, separate commits; do not commit generated artifacts (`target/`, `build/`, `.gradle/`, `node_modules/`, APKs,
  keys) and never commit a secret.
- Do not commit code that does not compile or has not been reviewed.
- **Linear history: never a merge commit.** Integrate with `git rebase` and fast-forward, or `git cherry-pick`; merge a PR
  with "Rebase and merge" (`gh pr merge --rebase`). This also holds when gathering several branches (worktrees, delegated
  work) into one: apply them one after the other, never `git merge`, not even temporarily.
- Line endings are normalized by `.gitattributes`: do not rewrite files only to change line endings.
- **Committing a finished feature needs no confirmation.** Once a feature is developed, reviewed, then tested (the
  checks of "Build and checks" for every platform it touches pass, and it compiles), commit it without asking the user.
  The review comes before the tests and is what satisfies "has been reviewed" above. This replaces any default "commit
  only when asked". Commit on the branch currently checked out where you work (the shared checkout or your own worktree):
  do not switch or create a branch for it. It covers committing only: never push, tag a release or open a PR without being
  asked.
- **Commit lock (several agents sharing one checkout).** The index is shared, so two agents staging at once corrupt each
  other's commits. Before the first `git add`, take the lock by creating the ref `refs/agents/committing`; creating it
  with an all-zero expected old value fails if it already exists, which makes it atomic:
  `git update-ref --create-reflog -m "<agent / feature>" refs/agents/committing HEAD 0000000000000000000000000000000000000000`.
  If it fails, another agent is staging: wait and retry. See who holds it and since when with
  `git reflog show --date=relative refs/agents/committing`; if it is older than 10 minutes, do not delete it, tell the
  user. Stage only the files of your own feature, by explicit path (never `git add -A`, `git add .` or `git commit -a`:
  other agents' unfinished changes are in the same working tree), check with `git diff --cached`, commit, then release with
  `git update-ref -d refs/agents/committing`, **also when the commit fails** (hook, conflict). The ref is local
  coordination only: it lives outside `refs/heads` and `refs/tags`, and is never pushed.
- **Exception: a dedicated worktree** (`git worktree`, own index and own branch) needs no lock. The lock is for agents
  working in the same checkout.
