Unicode true
Name "Fracture"
Icon "${APP_ICON}"
OutFile "${OUTPUT_EXE}"
RequestExecutionLevel admin
SilentInstall silent
SetCompressor /SOLID lzma

Section
  InitPluginsDir
  SetOutPath "$PLUGINSDIR"
  File /oname=Fracture.msi "${INPUT_MSI}"
  ClearErrors
  ExecWait '"$SYSDIR\msiexec.exe" /i "$PLUGINSDIR\Fracture.msi" /norestart' $0
  IfErrors 0 +2
    StrCpy $0 1603
  SetErrorLevel $0
SectionEnd
