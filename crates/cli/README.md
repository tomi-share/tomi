# `tomi` — the command line of Tomi

A small tool that sends text and files to your space **through the Tomi app that is already running on your Windows PC**.
It is not a second device of the space: it holds no key and no database, the app does. Windows only (on another system it
prints that and exits).

```
tomi send report.pdf notes.txt           one item with two files
tomi send -t "meeting at 3pm"            a text (a lone link becomes a link item)
echo hello | tomi send -                 the text from the standard input
tomi send --secret -                     a hidden item read from the standard input
tomi status                              is Tomi running, does this PC belong to a space, can it send
tomi version
```

Exit codes: `0` done, `1` failed (the message says why), `2` the command line was not understood. `tomi status` exits `1`
when the app cannot send.

## Turning it on

It is **off by default**. In Tomi, turn on *Settings > Command line*. While it is on, the app listens on a Windows named
pipe that only your user can open; turning it off (or quitting Tomi) closes the pipe. When the tool cannot reach the app it
says so and where to turn the option on.

## What it can and cannot do

- It can queue **one item** (text and/or files, hidden or not) and ask the status. The item goes through the same checks,
  the same queue and the same 3-second undo window as one composed in the app.
- It cannot read, list, copy or delete anything, pair, revoke or change a setting. No response carries any content.
- While it is on, any program running as you on this PC can use it (see [`docs/threat-model.md`](../../docs/threat-model.md),
  "Local interfaces"). A secret given with `-t` stays in the shell history and in the process list: read it from the
  standard input (`--secret -`).
- Files are given by path and opened by the app, which refuses a folder, a missing file, a relative path and anything over
  the limits (25 MB per file, 100 MB and 32 files per item).

## Building

```
cargo build -p tomi-cli --release        # target\release\tomi.exe
```

The installer does not ship it yet, and no `cli-v*` release exists: putting `tomi.exe` in the installer or in a release is a
follow-up ([`docs/RELEASES.md`](../../docs/RELEASES.md)).

## How it works

The wire contract is in [`crates/cli-protocol`](../cli-protocol) (shared with the app so that the two cannot drift): one JSON
line per request and per response over the pipe `\\.\pipe\tomi-share-cli-<your SID>`. The server side is
`apps/windows/src-tauri/src/cli_server.rs` (the pipe) and `cli_api.rs` (what a request does).
