# `tomi` — the command line of Tomi

A small tool with two separate jobs:

- send text and files to your space **through the Tomi app that is already running on your Windows PC**. It is not a
  second device of the space: it holds no key and no database, the app does. Windows only for now;
- read an **encrypted backup** offline with its recovery key, on any system ([below](#reading-an-encrypted-backup)).

```
tomi send report.pdf notes.txt           one item with two files
tomi send -t "meeting at 3pm"            a text (a lone link becomes a link item)
echo hello | tomi send -                 the text from the standard input
tomi send --secret -                     a hidden item read from the standard input
tomi send --secret --title "My site" -   the same, with a title (hidden with the item)
tomi status                              is Tomi running, does this PC belong to a space, can it send
tomi version
```

Exit codes: `0` done, `1` failed (the message says why), `2` the command line was not understood. `tomi status` exits `1`
when the app cannot send.

## Reading an encrypted backup

No app, no relay and no pairing: the directory of the backup and its recovery key are enough
([`docs/encrypted-backup.md`](../../docs/encrypted-backup.md)).

```
tomi backup verify  D:\tomi-backup --key-file key.txt            check everything, write nothing
tomi backup verify  D:\tomi-backup --key-file -                  type or pipe the key
tomi backup decrypt D:\tomi-backup --out D:\restored --key-file -
tomi backup decrypt D:\tomi-backup --out D:\restored --key-file - --include-secrets
```

- The recovery key is **never an argument** (it would stay in the shell history and in the process list): give the path of
  a file that holds it, or `-` to read one line of the standard input.
- `decrypt` writes `items.jsonl` and `files/` into an empty or new directory, **in clear**. Hidden items and their files
  are left out unless you pass `--include-secrets`. Delete the output once you are done with it.
- Items whose expiry has passed are not written.

## Turning it on

The tool comes with the Windows app (`%LOCALAPPDATA%\Tomi\bin\tomi.exe`), same version, updated with it.

It is **off by default**. In Tomi, turn on *Settings > Command line*, then open a **new** terminal: `tomi` is there. Turning the
option on adds that folder to the PATH of your Windows user; turning it off, or uninstalling Tomi, takes it away. If another
`tomi` comes earlier on the PATH (one built with `cargo install`, in `~\.cargo\bin`), that one keeps answering: remove it with
`cargo uninstall tomi-cli` to use the one of the app (`where.exe tomi` lists them).

While it is on, the app listens on a Windows named
pipe that only your user can open; turning it off (or quitting Tomi) closes the pipe. When the tool cannot reach the app it
says so and where to turn the option on.

## Title

`--title T` (or `--title=T`) names the item: one line, 300 characters at most, neither empty nor with line breaks, tabs or
control characters. It goes next to the content, never instead of it, and it wins over the title that a "Title https://…"
text carries. On a hidden item the title is hidden like the rest: the list still shows only "Hidden", and the title appears
once the item is revealed. It stays in the shell history and the process list, so put no secret value in it.

A Tomi app older than this option refuses a send with a title and asks for an update; nothing is sent without its title.

## What `send` can and cannot do

- It can queue **one item** (text and/or files, with or without a title, hidden or not) and ask the status. The item goes through the same checks,
  the same queue and the same 3-second undo window as one composed in the app.
- It cannot read, list, copy or delete anything, pair, revoke or change a setting. No response carries any content.
- While it is on, any program running as you on this PC can use it (see [`docs/threat-model.md`](../../docs/threat-model.md),
  "Local interfaces"). A secret given with `-t` stays in the shell history and in the process list: read it from the
  standard input (`--secret -`).
- Files are given by path and opened by the app, which refuses a folder, a missing file, a relative path and anything over
  the limits (30 MB per file by default, 100 MB and 32 files per item).

## Building

```
cargo build -p tomi-cli --release        # target\release\tomi.exe (target/release/tomi on Unix)
```

Only to work on it. `npm run tauri build` (in `apps/windows`) builds it by itself for the installer (`beforeBundleCommand`). Its
version is the one of the Windows app, not of the Rust workspace ([`docs/RELEASES.md`](../../docs/RELEASES.md)).

## How it works

The wire contract is in [`crates/cli-protocol`](../cli-protocol) (shared with the app so that the two cannot drift): one JSON
line per request and per response over the pipe `\\.\pipe\tomi-share-cli-<your SID>`. The server side is
`apps/windows/src-tauri/src/cli_server.rs` (the pipe) and `cli_api.rs` (what a request does).

On Unix the same lines go over a socket (`$XDG_RUNTIME_DIR/tomi/cli.sock`, on macOS
`~/Library/Caches/eu.shaffe.tomi/cli.sock`, mode `0600`). **No app listens on it yet**, so `send` and `status` say they
cannot reach Tomi there.
