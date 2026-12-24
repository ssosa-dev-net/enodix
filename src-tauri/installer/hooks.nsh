; enodix's additions to the NSIS installer Tauri generates (bundle >
; windows > nsis > installerHooks). scripts/release.mjs gives Tauri a file
; that defines these, then includes this one:
;
;   ENODIX_PRODUCT      the product name (also Tauri's PRODUCTNAME)
;   ENODIX_PUBLISHER    the publisher (bundle > publisher, Tauri's MANUFACTURER)
;   ENODIX_DESCRIPTION  the short description (bundle > shortDescription)
;   ENODIX_OLD_VENDOR   the vendor key's name before the publisher was set
;                        (the identifier's second part, Tauri's default)
;   ENODIX_CLI          the headless binary beside the app
;   ENODIX_WHEEL        this version's Python wheel, in python\
;   ENODIX_PYEAPI_WHEEL  the wheel of pyeapi (NAPALM's) beside it
;   ENODIX_FORMER_IDENTIFIERS  the former identifiers (#185), which the
;                        data folders and saved logins were named after,
;                        as the uninstaller's message names them
;   ENODIX_REMOVE_FORMER_FOLDERS  a macro: removes what is left in the
;                        user's two data folders under each former name
;
; One environment variable passes between them: ENODIX_INSTALLING_OVER, set
; by the installer (to the folder of the copy installed) for the
; uninstaller it may run (below).
;
; Tauri includes this file before its own defines and variables, so what is
; here runs only inside its sections (the four hook macros) or uses none of
; them (the version details and the function called at the window's start).

!include LogicLib.nsh

; The installer's own version details (Tauri sets the name, version and
; copyright).
VIAddVersionKey "CompanyName" "${ENODIX_PUBLISHER}"
VIAddVersionKey "Comments" "${ENODIX_DESCRIPTION}"

; Before the first page (not run in silent mode, which shows no window):
;
; - Copies installed before the publisher was set remember their folder
;   under the old vendor key, which this installer does not read: an
;   upgrade would go to the default folder, and "Uninstall before
;   installing" would not find the old copy. Take the folder over from
;   there (not over a folder given with /D=). A silent upgrade of a copy in
;   another folder needs /D=.
; - "Uninstall before installing", the reinstall page's default for an
;   upgrade run by hand, runs the installed copy's uninstaller without
;   /UPDATE (Tauri 2.12's PageLeaveReinstall; the app's own updater passes
;   /UPDATE and runs no uninstaller). An install follows it, so the
;   schedules' tasks must stay (#329): ENODIX_INSTALLING_OVER, set here to
;   the installed copy's folder, is inherited by that uninstaller, which
;   then leaves them. It dies with the installer: an uninstall started any
;   other way does not see it (unless the user's own environment sets it to
;   that very folder).
!define MUI_CUSTOMFUNCTION_GUIINIT EnodixBeforeTheFirstPage
Function EnodixBeforeTheFirstPage
  !if "${ENODIX_OLD_VENDOR}" != "${ENODIX_PUBLISHER}"
    ReadRegStr $0 HKCU "Software\${ENODIX_PUBLISHER}\${ENODIX_PRODUCT}" ""
    ReadRegStr $1 HKCU "Software\${ENODIX_OLD_VENDOR}\${ENODIX_PRODUCT}" ""
    ${If} $0 == ""
    ${AndIf} $1 != ""
      WriteRegStr HKCU "Software\${ENODIX_PUBLISHER}\${ENODIX_PRODUCT}" "" $1
      ${If} $INSTDIR == "$LOCALAPPDATA\${ENODIX_PRODUCT}"
        StrCpy $INSTDIR $1
      ${EndIf}
    ${EndIf}
  !endif
  ; The folder Tauri gives the uninstaller it runs (`_?=`, read from the
  ; same key).
  ReadRegStr $0 HKCU "Software\${ENODIX_PUBLISHER}\${ENODIX_PRODUCT}" ""
  ${If} $0 != ""
    System::Call 'kernel32::SetEnvironmentVariable(t "ENODIX_INSTALLING_OVER", t r0)'
  ${EndIf}
FunctionEnd

; Before anything is copied: a running headless binary of this folder (a
; script using it) is handled as Tauri handles the app: asked about, closed
; in silent and passive mode. Otherwise the old one would stay, beside a new
; app.
!macro NSIS_HOOK_PREINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${ENODIX_CLI}" "${ENODIX_CLI}"
!macroend

; Deletes the wheels of the package NAME in python\ but KEEP ("" for none).
!macro ENODIX_DELETE_WHEELS NAME KEEP
  FindFirst $R8 $R9 "$INSTDIR\python\${NAME}-*-py3-none-any.whl"
  ${DoWhile} $R9 != ""
    ${If} $R9 != "${KEEP}"
      Delete "$INSTDIR\python\$R9"
    ${EndIf}
    FindNext $R8 $R9
  ${Loop}
  FindClose $R8
!macroend

; After the files are in place: the wheels of other versions go (their
; names change with the version, so Tauri's uninstaller would never remove
; them); the old vendor key goes, the folder being remembered under the
; new one now.
!macro NSIS_HOOK_POSTINSTALL
  !insertmacro ENODIX_DELETE_WHEELS "${ENODIX_PRODUCT}" "${ENODIX_WHEEL}"
  !insertmacro ENODIX_DELETE_WHEELS "pyeapi" "${ENODIX_PYEAPI_WHEEL}"
  WriteRegStr SHCTX "${UNINSTKEY}" "Comments" "${ENODIX_DESCRIPTION}"
  !if "${ENODIX_OLD_VENDOR}" != "${MANUFACTURER}"
    DeleteRegKey HKCU "Software\${ENODIX_OLD_VENDOR}\${PRODUCTNAME}"
    DeleteRegKey /ifempty HKCU "Software\${ENODIX_OLD_VENDOR}"
  !endif
!macroend

; Before anything is removed: the app and the headless binary are closed
; (Tauri checks the app again right after: then nothing is running). The
; box's data is removed by Tauri's own template afterwards: the whole of
; $APPDATA\${BUNDLEID} (settings, the vault, known hosts) and of
; $LOCALAPPDATA\${BUNDLEID} (logs and, since 0.5.0, config backups, job
; results and the Python environment, #128). With
; "Delete the application data" ticked, and only then (never in silent mode
; or on an update, which show no such box), the saved logins are removed
; from Windows Credential Manager while the headless binary is still here
; (`--yes`: without it, the binary only says what it would remove), under
; the identifier and under the former ones (#185).
;
; On any uninstall but an update, data box ticked or not, the tasks the app
; registered with Task Scheduler for its schedules go too (#329): they
; would start a program that is no longer there. The schedules stay with
; the data (if it is kept): a later install registers them again at its
; first start. Not when the installer runs this uninstaller before
; installing over it (ENODIX_INSTALLING_OVER names this folder, see
; EnodixBeforeTheFirstPage): the copy installed next runs the same tasks,
; and its first start brings them up to date.
!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${ENODIX_CLI}" "${ENODIX_CLI}"
  ReadEnvStr $R7 ENODIX_INSTALLING_OVER
  ${If} $UpdateMode <> 1
  ${AndIf} $R7 != ""
  ${AndIf} $R7 == $INSTDIR
    DetailPrint "$(enodixSchedulesKept)"
  ${ElseIf} $UpdateMode <> 1
    DetailPrint "$(enodixRemoveSchedules)"
    nsExec::ExecToLog '"$INSTDIR\${ENODIX_CLI}" unregister-schedules --yes'
    Pop $0
    ${If} $0 != "0"
      DetailPrint "$(enodixSchedulesNotRemoved)"
      ${IfNot} ${Silent}
        MessageBox MB_ICONEXCLAMATION|MB_OK "$(enodixSchedulesNotRemoved)"
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    DetailPrint "$(enodixClearKeychain)"
    ; ENODIX_KEYCHAIN_PREFIX names another prefix (its tests' own): left set
    ; in the user's environment, `git` say, the uninstall would empty another
    ; program's saved logins. The binary honours it only with --test-run
    ; (#98), and without it clear-keychain refuses to run while it is set,
    ; so both variables are taken out of the environment the binary
    ; inherits: only the app's entries go. ENODIX_DATA_DIR too: with it the
    ; binary would remove the logins of that data folder in place of the
    ; installed app's (#519).
    System::Call 'kernel32::SetEnvironmentVariable(t "ENODIX_KEYCHAIN_PREFIX", p 0)'
    System::Call 'kernel32::SetEnvironmentVariable(t "ENODIX_FORMER_KEYCHAIN_PREFIXES", p 0)'
    System::Call 'kernel32::SetEnvironmentVariable(t "ENODIX_DATA_DIR", p 0)'
    nsExec::ExecToLog '"$INSTDIR\${ENODIX_CLI}" clear-keychain --yes'
    Pop $0
    ${If} $0 != "0"
      DetailPrint "$(enodixKeychainNotCleared)"
      MessageBox MB_ICONEXCLAMATION|MB_OK "$(enodixKeychainNotCleared)"
    ${EndIf}
  ${EndIf}
!macroend

; After Tauri's files are removed: every wheel of the product and of pyeapi
; left in python\ (only those: other files there are not touched), then the folder,
; then the install folder if it is empty. With "Delete the application
; data" ticked (never on an update), what is left under the former
; identifiers goes too (#185): the note the app leaves in place of each
; former folder, or a folder an older version made after the move.
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    !insertmacro ENODIX_REMOVE_FORMER_FOLDERS
  ${EndIf}
  !insertmacro ENODIX_DELETE_WHEELS "${ENODIX_PRODUCT}" ""
  !insertmacro ENODIX_DELETE_WHEELS "pyeapi" ""
  RMDir "$INSTDIR\python"
  RMDir "$INSTDIR"
!macroend
