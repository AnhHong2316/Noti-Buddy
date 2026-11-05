; Extra NSIS steps for the Claude Buddy installer (bundle.windows.nsis.installerHooks).

; Uninstall: remove Buddy's hooks from ~/.claude/settings.json so Claude Code stops calling a removed app.
; Skipped when the uninstaller runs as part of an update (the new version keeps using the hooks).
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --remove-hooks'
  ${EndIf}
!macroend
