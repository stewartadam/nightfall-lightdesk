; SPDX-License-Identifier: MPL-2.0
;
; This Source Code Form is subject to the terms of the Mozilla Public
; License, v. 2.0. If a copy of the MPL was not distributed with this
; file, You can obtain one at https://mozilla.org/MPL/2.0/.

; Tauri includes this file in the NSIS installer (bundle > windows > nsis > installerHooks in
; tauri.ci.conf.json). It puts the install directory, which holds nightfall-cli.exe, on the
; current user's PATH, and takes it off again on uninstall.
;
; NSIS strings stop at 1024 characters, so reading and rewriting PATH in NSIS itself could cut
; a long PATH short. PowerShell edits the registry value instead: it keeps unexpanded entries
; such as %USERPROFILE%, ignores case when matching, and leaves PATH untouched when the entry is
; already there or already gone. "$$" is a literal "$" in NSIS strings.

!define NIGHTFALL_POWERSHELL "$SYSDIR\WindowsPowerShell\v1.0\powershell.exe"

; Loads the user's PATH entries into $e and the install directory into $d.
!define NIGHTFALL_READ_PATH "$$d=$$env:NIGHTFALL_CLI_DIR; $$k=[Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment'); $$p=[string]$$k.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$e=@($$p.Split(';') | Where-Object {$$_ -ne ''});"

; Writes $r back as the user's PATH, keeping it expandable.
!define NIGHTFALL_WRITE_PATH "$$k.SetValue('Path', ($$r -join ';'), [Microsoft.Win32.RegistryValueKind]::ExpandString)"

; Runs one PowerShell edit of the user's PATH for the install directory, then tells open
; programs, such as Explorer, that the environment changed so new terminals see it.
!macro NIGHTFALL_EDIT_PATH SCRIPT
  Push $0
  System::Call 'Kernel32::SetEnvironmentVariable(t "NIGHTFALL_CLI_DIR", t "$INSTDIR")i'
  nsExec::ExecToLog `"${NIGHTFALL_POWERSHELL}" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "${NIGHTFALL_READ_PATH} ${SCRIPT}"`
  Pop $0
  ${If} $0 != 0
    DetailPrint "Could not update PATH for the Nightfall command-line tool ($0)"
  ${EndIf}
  Pop $0
  ; HWND_BROADCAST, WM_SETTINGCHANGE
  SendMessage 0xFFFF 0x1A 0 "STR:Environment" /TIMEOUT=5000
!macroend

; Closes a running nightfall-cli.exe, which would otherwise lock its file and stop an update or
; uninstall from replacing or removing it. Tauri's template does the same for the app itself,
; but its CheckIfAppIsRunning macro can't be inserted twice in one section, so this calls the
; same plugin directly. Interactive installs ask first, and Cancel stops the install.
!macro NIGHTFALL_CLOSE_CLI
  Push $R0
  !if "${INSTALLMODE}" == "currentUser"
    nsis_tauri_utils::FindProcessCurrentUser "nightfall-cli.exe"
  !else
    nsis_tauri_utils::FindProcess "nightfall-cli.exe"
  !endif
  Pop $R0
  ${If} $R0 = 0
    ${IfNot} ${Silent}
    ${AndIf} $PassiveMode <> 1
      MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "The Nightfall command-line tool (nightfall-cli) is running. Select OK to close it and continue." IDOK +2
      Abort
    ${EndIf}
    !if "${INSTALLMODE}" == "currentUser"
      nsis_tauri_utils::KillProcessCurrentUser "nightfall-cli.exe"
    !else
      nsis_tauri_utils::KillProcess "nightfall-cli.exe"
    !endif
    Pop $R0
    Sleep 500
  ${EndIf}
  Pop $R0
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro NIGHTFALL_CLOSE_CLI
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro NIGHTFALL_CLOSE_CLI
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro NIGHTFALL_EDIT_PATH "if ($$e -notcontains $$d) { $$r=$$e + $$d; ${NIGHTFALL_WRITE_PATH} }"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; An update that runs the uninstaller passes /UPDATE and installs into the same folder, so the
  ; PATH entry must stay.
  ${If} $UpdateMode <> 1
    !insertmacro NIGHTFALL_EDIT_PATH "$$r=@($$e | Where-Object {$$_ -ne $$d}); if ($$r.Count -ne $$e.Count) { if ($$r.Count) { ${NIGHTFALL_WRITE_PATH} } else { $$k.DeleteValue('Path', $$false) } }"
  ${EndIf}
!macroend
