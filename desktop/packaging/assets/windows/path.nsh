; Puts the folder holding cloak.exe on the PATH of the account that installs
; Cloak, and takes exactly that entry off again when Cloak is uninstalled.
; Tauri includes this file in its NSIS installer (`installerHooks`); the MSI
; does the same with path.wxs. A Path NSIS can't read or write whole is left
; as it is, so a long Path is never cut short.

!include LogicLib.nsh
!include WinMessages.nsh

; Reads the account's Path into $0 and the entry into $1, then goes through
; the Path item by item: $2 is 1 when the entry is there, $3 is the Path
; without it, and $4 is 0 when the Path couldn't be read whole.
!macro CLOAK_PATH_READ
  StrCpy $1 "$INSTDIR\cli"
  StrCpy $4 1
  ClearErrors
  ReadRegStr $0 HKCU "Environment" "Path"
  ${If} ${Errors}
    ; No Path yet, or one too long or not text: only the first may be written.
    StrCpy $0 ""
    StrCpy $5 0
    ${Do}
      ClearErrors
      EnumRegValue $6 HKCU "Environment" $5
      ${If} ${Errors}
      ${OrIf} $6 == ""
        ${ExitDo}
      ${EndIf}
      ${If} $6 == "Path"
        StrCpy $4 0
        ${ExitDo}
      ${EndIf}
      IntOp $5 $5 + 1
    ${Loop}
  ${Else}
    ; A Path that fills NSIS's string may have been cut short.
    StrLen $5 $0
    IntOp $6 ${NSIS_MAX_STRLEN} - 1
    ${If} $5 >= $6
      StrCpy $4 0
    ${EndIf}
  ${EndIf}
  StrCpy $2 0
  StrCpy $3 ""
  StrLen $5 $0
  StrCpy $6 0 ; where the item starts
  StrCpy $9 0 ; items kept
  ${For} $7 0 $5
    StrCpy $8 $0 1 $7
    ${If} $7 = $5
    ${OrIf} $8 == ";"
      IntOp $8 $7 - $6
      StrCpy $8 $0 $8 $6
      ${If} $8 == $1
        StrCpy $2 1
      ${Else}
        ${If} $9 > 0
          StrCpy $3 "$3;"
        ${EndIf}
        StrCpy $3 "$3$8"
        IntOp $9 $9 + 1
      ${EndIf}
      IntOp $6 $7 + 1
    ${EndIf}
  ${Next}
!macroend

!macro CLOAK_PATH_CHANGED
  SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=5000
!macroend

!macro NSIS_HOOK_POSTINSTALL
  !insertmacro CLOAK_PATH_READ
  ; Added only when it isn't there yet, so an update never adds it twice.
  ${If} $2 = 0
    ; The new Path, its ";" and one more must fit, so the uninstall reads it whole.
    StrLen $5 $0
    StrLen $6 $1
    IntOp $5 $5 + $6
    IntOp $5 $5 + 2
    ${If} $5 >= ${NSIS_MAX_STRLEN}
      StrCpy $4 0
    ${EndIf}
    ${If} $4 = 0
      DetailPrint "Cloak couldn't add itself to your PATH. To run cloak in a terminal, add $1 to it."
    ${Else}
      ; Always after a ";" of its own, so removing it gives back the Path as it was.
      ${If} $0 == ""
        StrCpy $0 $1
      ${Else}
        StrCpy $0 "$0;$1"
      ${EndIf}
      WriteRegExpandStr HKCU "Environment" "Path" $0
      !insertmacro CLOAK_PATH_CHANGED
    ${EndIf}
  ${EndIf}
!macroend

; After the files are gone, so an uninstall that stops early keeps the entry.
; When "Delete the application data" is checked, remove only non-financial data
; inside $LOCALAPPDATA\Regents\Cloak and preserve all wallet vaults, ledgers & journals (UPD06 / WIN-3).
!macro NSIS_HOOK_POSTUNINSTALL
  !insertmacro CLOAK_PATH_READ
  ${If} $4 = 0
    DetailPrint "Cloak couldn't remove itself from your PATH. Remove $1 from it."
  ${ElseIf} $2 = 1
    ${If} $3 == ""
      DeleteRegValue HKCU "Environment" "Path"
    ${Else}
      WriteRegExpandStr HKCU "Environment" "Path" $3
    ${EndIf}
    !insertmacro CLOAK_PATH_CHANGED
  ${EndIf}
  ${If} $DeleteAppDataCheckboxState = 1
    StrCpy $0 "$LOCALAPPDATA\Regents\Cloak"
    Delete "$0\config.json"
    Delete "$0\connected-apps.json"
    Delete "$0\ai-profile.json"
    Delete "$0\private-inbox.json"
    Delete "$0\rag.sqlite"
    Delete "$0\local-rag.sqlite3"
    Delete "$0\chats.sqlite3"
    Delete "$0\chat-history.sqlite3"
    Delete "$0\chat-history.sqlite3-wal"
    Delete "$0\chat-history.sqlite3-shm"
    Delete "$0\chat-history.sqlite3-journal"
    Delete "$0\websites.sqlite3"
    Delete "$0\websites.sqlite3-wal"
    Delete "$0\websites.sqlite3-shm"
    Delete "$0\voice-inbox.sqlite3"
    Delete "$0\voice-inbox.sqlite3-wal"
    Delete "$0\voice-inbox.sqlite3-shm"
    Delete "$0\recipes.sqlite3"
    Delete "$0\cloud-activity.json"
    Delete "$0\kv-cache-mode.txt"
    Delete "$0\pinned-models.json"
    Delete "$0\mesh-peers.json"
    RMDir /r "$0\permissions"
    RMDir /r "$0\knowledge-history"
    RMDir /r "$0\models"
    RMDir /r "$0\tor-data"
    RMDir /r "$0\run"
    RMDir /r "$0\memories"
    RMDir /r "$0\kv-cache"
    RMDir /r "$0\tray-icons"
    RMDir /r "$0\agent-backups"
    RMDir /r "$0\near-traces"
    RMDir /r "$0\offline-data"
    RMDir "$0"
  ${EndIf}
!macroend
