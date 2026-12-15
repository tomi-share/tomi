# Android push (UnifiedPush and FCM): implementation

Reference for whoever picks up this work. The normative rules are in `spec/api-v1.md` (§4.5, §6.3, §6.5, §1.3, §8.7); this
document says **where the code is, why it is built this way, how to put it into service and what is left to do**. The iPhone
equivalent is `docs/push-apns.md`.

## 1. The problem and the choice

The core's WebSocket doorbell only runs while the app is on screen. With the app closed, nothing arrives until it is reopened.
The relay can wake a device with a message that has **constant content** (no identifier, type, `seq` or counter); the app then
synchronizes and shows **its own** notifications, and never anything of a hidden item (golden rule 3). Two services carry that
message, and a phone uses **one at a time**:

| Service | When | Who is in the path |
|---|---|---|
| **UnifiedPush** | a distributor app (ntfy, ...) is installed | the distributor the person chose; no Google service |
| **Firebase Cloud Messaging** | no distributor, and the `play` build with Play services | Google |
| none | neither | today's behavior: items arrive when Tomi is opened |

Order of preference: UnifiedPush, then FCM, then none. The relay keeps one registration per device (`PUT /v1/me/push` replaces
the previous one), so switching service is just registering the new address.

## 2. Two builds (product flavors)

| Flavor | Contains | Published? |
|---|---|---|
| `foss` | UnifiedPush only. **No Firebase and no Play services library**: `./gradlew verifyFossIsGoogleFree` (part of `check`, run by CI) fails otherwise | **yes**, it is what CI publishes, under the same file names as before |
| `play` | `foss` + Firebase Cloud Messaging (`firebase-messaging`, through the Firebase BOM) | **no**: CI builds it in the same run as `foss` (workflow artifact `tomi-android-play-release.apk`) but never publishes it. Publishing one is **a decision that has not been taken** |

`assembleDebug`, `testDebugUnitTest` and `lintDebug` cover both flavors. `build-apps.yml` builds `assembleFossRelease` and
`assemblePlayRelease` in one Gradle run and keeps both APKs as workflow artifacts; only `app/build/outputs/apk/foss/release` is
published, under the same name as before (`tomi-android-release.apk`, then `tomi-android-X.Y.Z.apk`), with the same application
id and signing key. The `play` APK is `tomi-android-play-release.apk` (`docs/RELEASES.md`). Code that differs lives in `app/src/foss` and `app/src/play`
(`push/FlavorPush.kt`, which says which services the build has); everything else is in `app/src/main`.

## 3. Where the code is (`apps/android/app/src`)

| File | Role |
|---|---|
| `main/.../push/PushProvider.kt` | `PushService` (`unifiedpush`, `fcm`), `PushAddress` (no readable form: it is a secret), `PushProvider` (one way of being woken) |
| `main/.../push/PushManager.kt` | Picks the first usable service, starts it, gives its address to the relay, keeps it right (details below). `PushState` is what the screen shows |
| `main/.../push/PushWake.kt` | What a wake-up does, for every service: an expedited WorkManager job (`PushSyncWorker`) that runs `AppContainer.syncAfterWake()` |
| `main/.../push/UnifiedPush.kt` | `UnifiedPushProvider` (the connector library), `TomiPushService` (receives endpoint, messages, unregistration) |
| `play/.../push/Fcm.kt`, `FlavorPush.kt` | `FcmProvider` (manual `FirebaseOptions`, Play services check), `TomiFirebaseService`; `FlavorPush.onApplicationCreate` starts the Firebase app when the process starts, so a wake-up that starts it finds Firebase there |
| `play/AndroidManifest.xml` | The FCM service, and automatic initialisation and analytics switched off |
| `main/.../ui/push/PushSettingsScreen.kt` | The Notifications screen (menu "..." of the feed): switch, service in use and what it learns, distributor chooser, link to the list of distributors, battery note |
| `main/.../push/PushHint.kt`, `ui/feed/PushHintBanner.kt` | When the feed's banner "install a UnifiedPush app" shows (`PushHint.shouldShow`), and the banner itself with its view model |
| `main/.../notify/IncomingNotifier.kt` | Unchanged rules; gained `awaitPrimed()` (see "Wake-up") |
| `main/.../core/TomiCore.kt`, `RealTomiCore.kt` | `registerPush(provider, token)` / `unregisterPush()`; nothing in the demo or outside a space |
| `main/.../UserPrefs.kt` | The person's switch, and "the relay may hold an address" |
| `main/res/values*/strings.xml` | `push_*` and `menu_push`, in the 15 languages (and the regenerated Apple catalog) |
| `test/.../push/PushManagerTest.kt` | The decisions of the manager, with doubles |

Core: no behavior change. `register_push(provider, token)` already existed; its documentation now lists `unifiedpush`
(token = endpoint URL). `sync(push_token)` stays ignored.

## 4. Registration (`PushManager`)

One function, `reconcile`, looks at the inputs that can change the answer (in a real space, not the demo; the person's switch;
the services that are usable; network; foreground; an address that arrived) and does only the difference:

- **Once in a real space**, again **when the address changes**, **at each start**, and when the next space is joined (the flow
  of `isPaired` triggers it). Never in the demo. The token or endpoint is not stored: the service gives it again at each start
  (`UnifiedPush.register` makes the distributor send the endpoint back; FCM `getToken`).
- A service is **started once per run** (not at each reconcile, or the distributor's answer would trigger another registration).
- **Turning push off**, or having no usable service any more: the service forgets the phone (`PushProvider.stop`:
  `UnifiedPush.unregister`, FCM `deleteToken`) and the relay is told (`DELETE /v1/me/push`). If the relay cannot be reached,
  `relayMayHoldAddress` stays true and the call is made at the next start or change. Leaving the space needs no call: the relay
  drops the registration itself.
- **Several distributors and none chosen**: UnifiedPush does not start, FCM (if any) is used meanwhile, and the screen offers
  the choice. Chosen from the screen with `PushManager.choose`.
- **Distributor removed**: `isUsable` is false at the next look (start, return to the foreground, the Notifications screen);
  the next service takes over, or none (and the relay is told). **The distributor unregisters us** (`onUnregistered`,
  registration refused): the service is left alone for the rest of the run, so it is not asked again against the person's
  will; toggling the switch, choosing another distributor or restarting tries again.
- **A relay that does not send through the service** is not used for it (see "What the relay says" below). A relay older than this
  version that does not know the provider at all (`422`), or the network being down: `relayFailed`, tried again at the next
  change, return to the foreground or network.

### What the relay says

A relay accepts a registration for a service it does not serve (spec §4.5: nothing is sent, the address is kept so the service can be
switched on later), so the answer to `PUT /v1/me/push` proves nothing about whether a wake-up will ever come. The relay therefore
announces the services that can really send in its `features` (`push_unifiedpush`, `push_fcm`, `push_apns`, with `push_listed` meaning
"this is the complete list", spec §4.2). The core reads them at each session and keeps them (`Engine::relay_push_services`, FFI
`relayPushServices`, no network); `PushManager.reconcile` reads them each time it looks:

- listed: the service is used as usual; not listed: it is not started and nothing is registered, and an address registered earlier is
  taken back (`DELETE /v1/me/push`). With the order UnifiedPush, then FCM, a relay that serves FCM only gets FCM;
- the relay serves nothing this build has (`PushState.relayOffers` false): the feed does not offer the Notifications screen or the
  "install a distributor" hint (a distributor would change nothing), and the screen, if it is open, says that the relay does not send
  wake-ups;
- not announced (a relay older than the announcement, no session yet, the demo): the app behaves as before and registers.

The list is read at the session opening, so an administrator who switches a service on and restarts the relay is noticed at the next
session, and the app registers the next time it looks (return to the foreground, the Notifications screen).

## 5. Wake-up

`TomiPushService.onMessage` / `TomiFirebaseService.onMessageReceived` do one thing: `PushWake.enqueue`. The content of the
message is **never read** (nothing to log, nothing to trust). The expedited job waits for the app container (the process may
have been started by the wake-up), waits for `IncomingNotifier` to have taken the existing feed as history
(`awaitPrimed`: otherwise the sync would make the new items part of that history and nothing would be announced), then calls
`core.sync()`. The notifications are the existing ones (`IncomingNotifier` and `IncomingNotifications`): a hidden item, an
unreadable one and an "after first read" one show nothing of themselves (`NotificationContent.isConcealed`), and nothing is
shown while the app is on screen. **Contact requests** (`docs/contacts-direct-sharing.md` §14.8) wake the app the same way, with the same constant payload (the relay rings the contact-capable devices only): `syncAfterWake` also waits for `RequestNotifier` to know the requests already held, then hands it the number of new requests the sync reported (`TomiCore.sync` returns a `SyncReport`), and the app posts ONE generic "New request" notification (channel `contact_requests`; no name, file, size or count; no button, never "Accept"; the tap opens the Requests screen), unless the app is on screen. A wake-up that arrives while a sync runs is queued behind it. A failed sync (offline) is not
retried by the job: the next wake-up, the doorbell or the cursor catch-up covers it.

**Just after the app left the screen.** Its WebSocket can stay registered at the relay for up to 45 s (process frozen, network
changed), and a doorbell written to it is lost. The relay therefore asks the phone to confirm each doorbell and sends the push after
10 s without an answer, or as soon as the connection ends (`spec/api-v1.md` §5.3, §6.3; `Unconfirmed` in
`apps/relay/src/routes/ws.rs`). Nothing to do in the app. A relay older than this loses the push of an item that arrives in that window.

**Presence plays no part today.** The relay can keep a phone quiet while another device is in use (§6.1, §6.2), but no app sends
`PUT /v1/me/presence`: every item rings everywhere, with high urgency.

**If no notification comes**, in this order: the Notifications screen names a service ("On, through ..."; if the screen is not in the
menu, the relay does not send through any service of this build); `push` is `true` for the phone in `tomi-relay admin devices`;
`tomi-relay admin status` lists the service; the notifications of Tomi and of the distributor are allowed by Android, and neither app
is restricted by the battery settings. With Tomi on screen there is no notification, this is intended.

## 6. Settings, and the hint in the feed

Notifications (menu "..." of the feed, hidden in the demo): the switch (on by default), a line naming the service in use
("On, through ntfy (UnifiedPush)"), what that service learns (its address and the time of each signal, never content), what to
do when none is available (install a UnifiedPush distributor such as ntfy, with a button that opens the project's list of
distributors, `unifiedpush.org/users/distributors`, in the browser), the distributor chooser when there are several, and the note
that **battery optimization can delay wake-ups** with a button to the system screen.

**The hint.** In the `foss` build there is no fallback: with no distributor, nothing arrives while Tomi is closed, and that used
to be said only in the menu. A phone where no service can be used (no distributor and no Google service: `PushState.usable` is
empty), in a real space and with the switch on, now gets a banner at the top of the feed (`PushHintBanner`, the same card as the
other banners): "Set up" opens the Notifications screen, "Later" dismisses it for good (`UserPrefs.pushHintDismissed`). It goes
away by itself once a distributor is installed, and is never shown in the demo or in a build where Firebase can take over.
The rule is `PushHint.shouldShow` (tested in `PushHintTest`). It follows the UnifiedPush guidance (`unifiedpush.org/developers/ux`):
fall back when no distributor is available, and inform the person before asking them to choose.

## 7. Putting it into service

In this order: **the relay first**. A relay older than this version refuses the provider (`422`): the app keeps working and retries.
A current relay with the service switched off accepts and keeps the registration (so that it can be switched on later) but announces
that it does not send: the app then registers nothing and does not offer the Notifications screen ("What the relay says").

1. **Relay**: switch UnifiedPush on in the web panel (Settings, "Notifications push": immediate, no restart), or `unifiedpush = true`
   (`TOMI_RELAY_UNIFIEDPUSH=true`) and a restart; `tomi-relay admin status` lists `unifiedpush`
   (`infra/README.md`, `infra/forge/recipes.md` 5 ter). The phone learns it at its next session. For FCM: the service-account file (`infra/forge/recipes.md` 5).
2. **UnifiedPush phone**: install a distributor (ntfy from F-Droid or the Play Store), install the `foss` APK, open Tomi in the
   space. Notifications must say "On, through ntfy". Close Tomi, send from another device: a notification within seconds.
3. **FCM phone** (`play` build): create a Firebase project **for the application id of the build**, add the Android app, take
   its four values and give them to Gradle as properties or environment variables, never in the repository:
   `TOMI_FCM_PROJECT_ID`, `TOMI_FCM_APP_ID` (`1:<number>:android:<hex>`), `TOMI_FCM_API_KEY`, `TOMI_FCM_SENDER_ID`
   (all four or none; each is checked against the shape Firebase uses). Restrict the API key to the package in the Google Cloud
   console. **No `google-services.json` and no Google Services plugin are used**: `FcmProvider` builds `FirebaseOptions` from
   those four values, and `google-services.json` is in `.gitignore` anyway. Without the values the `play` build compiles and
   runs with FCM switched off (UnifiedPush still works), which is also what a fork gets until it has its own project
   (`docs/FORKING.md`). The relay needs the service account of the same Firebase project.

## 8. What was and was not tried

**Tried** (on the development machine, 2026-11-30):

- Relay: unit tests and integration tests with local doubles of the distributor and of Google (registration, every
  request-forgery vector of §6.5, constant message, 404/410/5xx, health per service). The real HTTP client was tried only for
  what it refuses (loopback, private and link-local addresses never get a connection).
- App: `PushManagerTest` (15 tests: registration once, again on change, order of services, switch, offline, relay refusal,
  distributor removed, several distributors, service unregistering us, no registration in the demo or outside a space);
  `assembleDebug`, `testDebugUnitTest`, `lintDebug` and `verifyFossIsGoogleFree` pass for **both** flavors; the `play` build also
  compiles with the four FCM values given (made-up values).

**Not tried — nothing below ran on a phone or against a real service**:

- **UnifiedPush with a real distributor (ntfy)** against a deployed relay: no phone or emulator was available. Not seen:
  the endpoint coming back from ntfy, the relay's POST reaching it, the wake-up, the sync and the notification.
- **FCM** against Google: no Firebase project, so no real token, no real message; `FcmProvider` and `TomiFirebaseService` were
  only compiled. Whether `FirebaseMessaging.getToken` works with `firebase_messaging_auto_init_enabled=false` and a manually
  built `FirebaseApp` is **to confirm** on a device.
- The real HTTP client of the relay against a real https distributor (certificate, timeouts), and the system resolver
  returning several addresses.
- Doze, app standby, battery optimization: the claim that a wake-up arrives in time is the services' (and the vendor's), not
  something this code was measured on. The expedited job is out of quota after many wake-ups and then runs as an ordinary
  job (later).

To try UnifiedPush: install ntfy (F-Droid), the `foss` debug APK (`installFossDebug`), switch UnifiedPush on on the relay (web panel or `unifiedpush = true`),
join a space, open Notifications (it must say "On, through ntfy"), close Tomi, send from another device.

## 9. What is left to do

- Decide whether a `play` APK is published (and where). Today only `foss` is.
- On-device tests of both services against a deployed relay (see 8), including the FCM token with automatic initialisation off.
- The Firebase project exists and CI builds the `play` APK with its values (`TOMI_FCM_*`, artifact `android-apk` of a release run). Its
  service account must be on the relay before any `play` build is distributed.
- A distributor that requires Web Push encryption (RFC 8291) is not served: the relay sends a plain POST.
- UnifiedPush transient failures are not in the relay's health (a broken relay egress would not show in `admin status`).
- No end-to-end instrumented test of the service callbacks; the decisions are unit-tested (`PushManagerTest`), the connector
  and Firebase are not.
