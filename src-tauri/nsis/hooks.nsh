; ─── SpaleVoice installer hooks ───────────────────────────────────────────────
;
; Inserted by nsis/installer.nsi (the forked tauri-bundler template) at the
; points it names. Two hooks, and the first exists for one reason: this
; installer lands on top of an electron-builder install of the same program, in
; the same folder, under the same uninstall key — and nothing in the stock
; template knows that install is there.

; ─── Remove the Electron install this one replaces ────────────────────────────
;
; electron-builder left its own uninstaller in the folder, and that program is
; the right tool: it knows every file it wrote, the shortcuts it made and the
; registry key it owns, and it takes all of them quietly with /S. Running it
; here is what keeps a "smaller" release from leaving 340 MB of Chromium behind
; it — that is what the Electron install's own EstimatedSize says it weighs.
;
; WHAT SAYS THIS IS THE ELECTRON INSTALL. `resources\app.asar` — the packed
; application, which only the Electron build has. The uninstaller's FILENAME
; cannot be the test the way it is in SpaleStudio's fork: this build keeps
; electron-builder's "Uninstall SpaleVoice.exe" for its own uninstaller too,
; because the install is found by reading that name out of
; UninstallString. Testing the name alone would make a plain tauri reinstall
; uninstall itself here.
;
; Three things about how the uninstaller is run:
;
;   _?=$INSTDIR makes it run IN PLACE. Without that an NSIS uninstaller copies
;   itself to %TEMP%, starts the copy and returns at once — so ExecWait would
;   come back before anything was removed, with an exit code that means
;   nothing. In place, it finishes before this continues and the code is real.
;   The price is that it cannot delete its own file; that is done below.
;
;   SetOutPath $TEMP first. The section has just made $INSTDIR the working
;   directory, and a folder that is somebody's working directory cannot be
;   removed. The uninstaller would leave it half-empty and report success.
;
;   Nothing of the new program has been written when this runs — the check for
;   a running SpaleVoice has passed, and the File commands come after. So a
;   failure here aborts with the old install still whole, which is the only
;   honest outcome: a folder holding half of two versions runs neither.
!macro NSIS_HOOK_PREINSTALL
  ; What is on the desktop and in the Start menu right now, read BEFORE the
  ; uninstaller below deletes both. The Electron installer made those two
  ; shortcuts itself, with a page that defaulted to yes, and its uninstaller
  ; removes them unconditionally on the way out. Section Install puts back the
  ; ones that were there; it never creates one that was not.
  StrCpy $HadDesktopShortcut 0
  StrCpy $HadStartMenuShortcut 0
  ${If} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
    StrCpy $HadDesktopShortcut 1
  ${EndIf}
  ${If} ${FileExists} "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    StrCpy $HadStartMenuShortcut 1
  ${EndIf}

  ${If} ${FileExists} "$INSTDIR\resources\app.asar"
  ${AndIf} ${FileExists} "$INSTDIR\${UNINSTALLERFILE}"
    SetOutPath $TEMP
    DetailPrint "Removing the previous SpaleVoice..."
    ClearErrors
    ExecWait '"$INSTDIR\${UNINSTALLERFILE}" /currentuser /S _?=$INSTDIR' $0
    ${If} ${Errors}
      StrCpy $0 2
    ${EndIf}
    ${If} $0 <> 0
    ${OrIf} ${FileExists} "$INSTDIR\resources\app.asar"
      SetOutPath $INSTDIR
      MessageBox MB_ICONEXCLAMATION|MB_OK "The previous version of SpaleVoice could not be removed (code $0). Nothing has been changed." /SD IDOK
      Abort "The previous version of SpaleVoice could not be removed."
    ${EndIf}
    Delete "$INSTDIR\${UNINSTALLERFILE}"
    SetOutPath $INSTDIR
  ${EndIf}
!macroend

; ─── Keep the Electron installer's shortcut memory alive ──────────────────────
;
; The Electron installer reads these two values in its customInit and repeats
; the answers on a silent upgrade, and its uninstaller — which the hook above
; just ran — deletes the whole key. Left deleted, a rollback to the Electron
; build finds nothing, falls back to yes for both, and puts a desktop icon in
; front of somebody who removed one on purpose.
;
; They are written from what is actually on disk at this moment, so they cannot
; drift from the truth. The desktop value is written again by
; CreateOrUpdateDesktopShortcut, because the finish page offers that icon after
; this hook has already run.
!macro NSIS_HOOK_POSTINSTALL
  StrCpy $R9 "0"
  ${If} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
    StrCpy $R9 "1"
  ${EndIf}
  WriteRegStr HKCU "Software\${PRODUCTNAME}" "ShortcutDesktop" "$R9"

  StrCpy $R9 "0"
  ${If} ${FileExists} "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    StrCpy $R9 "1"
  ${EndIf}
  WriteRegStr HKCU "Software\${PRODUCTNAME}" "ShortcutStartMenu" "$R9"
!macroend
