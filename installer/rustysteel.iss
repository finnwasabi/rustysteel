; Per-user installer, no admin rights. Build: ISCC installer\rustysteel.iss (after cargo build --release --workspace)
#define Version "0.6.0"
; Where cargo builds: ISCC /DBuild=D:\somewhere, or the usual folder
#ifndef Build
#define Build "..\target"
#endif
#define Bin Build + "\release"

[Setup]
AppId={{6E0B2C57-6B0B-4C38-9D0E-2B0B8C5E7A41}
AppName=RustySteel GG
AppVersion={#Version}
AppPublisher=finnwasabi
DefaultDirName={localappdata}\Programs\RustySteelGG
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
DisableDirPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\rustysteel.exe
OutputDir={#Build}\installer
OutputBaseFilename=RustySteelGG-{#Version}-setup
Compression=lzma2
SolidCompression=yes
; The program is asked to quit in PrepareToInstall instead.
CloseApplications=no

[Files]
Source: "{#Bin}\rustysteel.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\rustysteel-capture.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\rustysteel-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
; Built on its own, see tools\speech\README.md
Source: "{#Build}\speech\own\rustysteel-speech.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\RustySteel GG"; Filename: "{app}\rustysteel.exe"

[Registry]
; Written by the app when the user turns it on. Listed here only so that uninstalling removes it.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "RustySteelGG"; Flags: dontcreatekey uninsdeletevalue
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\RunOnce"; ValueType: none; ValueName: "RustySteelGG"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\rustysteel.exe"; Description: "Start RustySteel GG"; Flags: nowait postinstall skipifsilent
; A silent update has no last page. Started by the shell, so that it does not inherit anything from the program that ran the installer.
Filename: "{win}\explorer.exe"; Parameters: """{app}\rustysteel.exe"""; Flags: nowait; Check: SilentUpdate

[Code]
var
  WasRunning: Boolean;

function SilentUpdate: Boolean;
begin
  Result := WizardSilent and WasRunning;
end;

procedure QuitRunning;
var
  Code, I: Integer;
begin
  if not FileExists(ExpandConstant('{app}\rustysteel.exe')) then exit;
  Exec(ExpandConstant('{app}\rustysteel.exe'), '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  // The answer comes before the process has ended, so wait for its mutex to go.
  for I := 1 to 150 do begin
    if not CheckForMutexes('Local\RustySteelGG') then break;
    Sleep(100);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  WasRunning := WasRunning or CheckForMutexes('Local\RustySteelGG');
  QuitRunning;
  Result := '';
  if CheckForMutexes('Local\RustySteelGG') then
    Result := 'RustySteel GG is still running. Quit it from its icon next to the clock, then try again.';
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then QuitRunning;
end;
