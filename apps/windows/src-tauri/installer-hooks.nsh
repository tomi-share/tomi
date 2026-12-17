; NSIS hooks of the Tomi installer (bundle > windows > nsis > installerHooks).
; Syntax: Tauri NSIS bundler, macros NSIS_HOOK_PREINSTALL / POSTINSTALL / PREUNINSTALL /
; POSTUNINSTALL, inserted by the generated installer.nsi (installMode currentUser, so
; $APPDATA is the current user's).

; The `tomi` command-line tool, built by `beforeBundleCommand` (tauri.conf.json). It is copied from
; here and not through `bundle.resources`: a resource must exist for `cargo check` and `cargo test`
; too. A missing file stops the build of the installer. It has a folder of its own because that
; folder is what the app puts on the PATH, only while "Command line" is on (src/cli_path.rs).
!define TOMI_CLI_SOURCE "${__FILEDIR__}\target\cli\release\tomi.exe"

; Frees "$INSTDIR\bin\tomi.exe". A running program cannot be deleted or overwritten but it can be
; moved, so a `tomi` waiting in a terminal neither blocks an update nor keeps the folder after an
; uninstall: its file ends its life in the temporary folder.
!macro TOMI_REMOVE_CLI
  Delete "$INSTDIR\bin\tomi.exe"
  ${If} ${FileExists} "$INSTDIR\bin\tomi.exe"
    GetTempFileName $0
    Delete "$0"
    Rename "$INSTDIR\bin\tomi.exe" "$0"
  ${EndIf}
!macroend

; Takes the folder of `tomi` off the PATH. Done by the app, while it is still there: NSIS cuts the
; strings it reads at 1024 characters and would damage a long PATH. Not during an update: the
; setting is kept, so the entry is too (and the app puts it back at launch if it is missing).
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
  ${AndIf} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --remove-cli-from-path'
  ${EndIf}
!macroend

; The "Send to > Tomi" shortcut is written by the app itself at launch (src/sendto.rs), not by the
; installer, so the generated uninstaller does not know it. It goes with the app, but not during
; an update ($UpdateMode = 1: the uninstaller runs first, the new version keeps the shortcut).
; The app does not rewrite the shortcut when the same build is installed again (the settings that
; remember it survive an uninstall), so a fresh install (not an update) creates it here. It is
; only created when missing; the app rewrites it itself when the executable changes.
!macro NSIS_HOOK_POSTINSTALL
  !insertmacro TOMI_REMOVE_CLI
  SetOutPath "$INSTDIR\bin"
  File "/oname=tomi.exe" "${TOMI_CLI_SOURCE}"
  SetOutPath "$INSTDIR"

  ${If} $UpdateMode <> 1
    ${IfNot} ${FileExists} "$APPDATA\Microsoft\Windows\SendTo\Tomi.lnk"
      CreateShortCut "$APPDATA\Microsoft\Windows\SendTo\Tomi.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    ${EndIf}
  ${EndIf}
!macroend

; The generated uninstaller has already tried to remove $INSTDIR, which `bin` kept from being empty.
!macro NSIS_HOOK_POSTUNINSTALL
  !insertmacro TOMI_REMOVE_CLI
  RMDir "$INSTDIR\bin"
  RMDir "$INSTDIR"

  ${If} $UpdateMode <> 1
    Delete "$APPDATA\Microsoft\Windows\SendTo\Tomi.lnk"
  ${EndIf}
!macroend
