Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma

!include "MUI2.nsh"

Name "SilverCraft"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\SilverCraft"
InstallDirRegKey HKCU "Software\Maierhofer-Technology\SilverCraft" "${ARCH}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${PAYLOAD}/LICENSE"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "SilverCraft"
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File "${PAYLOAD}/silvercraft.exe"
  File "${PAYLOAD}/LICENSE"
  File "${PAYLOAD}/third-party-notices.txt"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateDirectory "$SMPROGRAMS\SilverCraft"
  CreateShortcut "$SMPROGRAMS\SilverCraft\SilverCraft.lnk" "$INSTDIR\silvercraft.exe"
  WriteRegStr HKCU "Software\Maierhofer-Technology\SilverCraft" "${ARCH}" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SilverCraft" "DisplayName" "SilverCraft"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SilverCraft" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SilverCraft" "Publisher" "Maierhofer-Technology"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SilverCraft" "UninstallString" '"$INSTDIR\Uninstall.exe"'
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\SilverCraft\SilverCraft.lnk"
  RMDir "$SMPROGRAMS\SilverCraft"
  Delete "$INSTDIR\silvercraft.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\third-party-notices.txt"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\SilverCraft"
  DeleteRegValue HKCU "Software\Maierhofer-Technology\SilverCraft" "${ARCH}"
SectionEnd
