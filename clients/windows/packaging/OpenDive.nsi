; OpenDive for Windows: the app and the bundled brain (a standalone CPython in
; brain\ next to the exe). NSIS 3, built by build-installer.ps1, which stages the
; files and passes VERSION, STAGE, ICON, OUT and SIZE_KB. Installs for the
; current user, so it never asks for an administrator. It only ever removes
; what it installed: %USERPROFILE%\.opendive and saved keys stay.
Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
ManifestDPIAware true

!define NAME "OpenDive"
!define UNKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenDive"

!include MUI2.nsh
!include LogicLib.nsh
!include WordFunc.nsh
!insertmacro VersionCompare

Name "${NAME}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\OpenDive"
BrandingText " "
ShowInstDetails nevershow
ShowUninstDetails nevershow
AutoCloseWindow true

VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "${NAME}"
VIAddVersionKey CompanyName "${NAME}"
VIAddVersionKey LegalCopyright "${NAME}"
VIAddVersionKey FileDescription "${NAME} setup"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey ProductVersion "${VERSION}"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Only processes whose exe lives inside the install folder: OpenDive.exe and
; the brain's python.exe. Never a match by image name.
!define PS_LIST `Get-CimInstance Win32_Process | Where-Object { $$_.ExecutablePath -and $$_.ProcessId -ne $$PID -and $$_.ExecutablePath.StartsWith($$env:OD_DIR + [char]92, [StringComparison]::OrdinalIgnoreCase) }`

; The user PATH entry is edited in the registry as an expandable string, so
; other entries keep their %VARIABLES% and a long PATH is never truncated.
!define PS_PATH `$$k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $$true); $$v = [string]$$k.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); $$p = @($$v -split ';' | Where-Object { $$_ -and $$_.TrimEnd([char]92) -ne $$env:OD_DIR }); if ($$env:OD_OP -eq 'add') { $$p += $$env:OD_DIR }; $$k.SetValue('Path', ($$p -join ';'), [Microsoft.Win32.RegistryValueKind]::ExpandString)`

!macro Helpers un
  Function ${un}CloseApp
    System::Call 'Kernel32::SetEnvironmentVariable(t "OD_DIR", t "$INSTDIR")'
    nsExec::Exec `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "if (@(${PS_LIST}).Count) { exit 1 }"`
    Pop $0
    ${If} $0 == 1
      MessageBox MB_OKCANCEL|MB_ICONINFORMATION "${NAME} is running. Press OK to close it and continue." /SD IDOK IDOK +2
      Abort
      nsExec::Exec `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "${PS_LIST} | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force }; Start-Sleep -Seconds 1"`
      Pop $0
    ${EndIf}
  FunctionEnd

  Function ${un}PathEntry
    ; $0 = 'add' or "remove"
    System::Call 'Kernel32::SetEnvironmentVariable(t "OD_DIR", t "$INSTDIR")'
    System::Call 'Kernel32::SetEnvironmentVariable(t "OD_OP", t "$0")'
    nsExec::Exec `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "${PS_PATH}"`
    Pop $0
    SendMessage 0xFFFF 0x001A 0 "STR:Environment" /TIMEOUT=5000
  FunctionEnd
!macroend
!insertmacro Helpers ""
!insertmacro Helpers "un."

Function .onInit
  ReadRegStr $0 HKCU "${UNKEY}" "DisplayVersion"
  ${If} $0 != ""
    ${VersionCompare} $0 "${VERSION}" $1
    ${If} $1 == 1
      MessageBox MB_OK|MB_ICONSTOP "A newer version of ${NAME} is already installed." /SD IDOK
      Abort
    ${EndIf}
  ${EndIf}
  Call CloseApp
FunctionEnd

Section "Install"
  SetOutPath "$INSTDIR"
  ; Replace in place: drop the old tree first so files a new version no longer
  ; ships do not linger. Only a folder that is already an OpenDive install.
  ${If} ${FileExists} "$INSTDIR\OpenDive.exe"
    RMDir /r "$INSTDIR"
  ${EndIf}
  SetOutPath "$INSTDIR"
  File /r "${STAGE}\*.*"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\OpenDive.exe" "" "$INSTDIR\OpenDive.exe" 0
  StrCpy $0 'add'
  Call PathEntry

  WriteRegStr HKCU "${UNKEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNKEY}" "Publisher" "${NAME}"
  WriteRegStr HKCU "${UNKEY}" "DisplayIcon" "$INSTDIR\OpenDive.exe"
  WriteRegStr HKCU "${UNKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNKEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNKEY}" "EstimatedSize" ${SIZE_KB}
  WriteRegDWORD HKCU "${UNKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNKEY}" "NoRepair" 1
SectionEnd

; Not on a silent install (/S), so an update from the app is never silent but a
; scripted install does not pop the app up.
Function .onInstSuccess
  ${IfNot} ${Silent}
    SetOutPath "$INSTDIR"
    Exec '"$INSTDIR\OpenDive.exe"'
  ${EndIf}
FunctionEnd

Function un.onInit
  Call un.CloseApp
FunctionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  StrCpy $0 "remove"
  Call un.PathEntry
  ; Drop the app's "start with Windows" entry.
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "OpenDive"
  DeleteRegKey HKCU "${UNKEY}"
  ; Only the install folder itself, and only if it is ours.
  StrCpy $0 $INSTDIR 9 -9
  ${If} $0 == "\OpenDive"
  ${AndIf} ${FileExists} "$INSTDIR\OpenDive.exe"
    SetOutPath "$TEMP"
    RMDir /r "$INSTDIR"
  ${EndIf}
SectionEnd
