; Per-user installer, no admin rights. Build: ISCC installer\rustysteel.iss (after cargo build --release --workspace)
; Where cargo builds: ISCC /DBuild=D:\somewhere, or the usual folder
#ifndef Build
#define Build "..\target"
#endif
#define Bin Build + "\release"
#define Version GetStringFileInfo(Bin + "\rustysteel.exe", "ProductVersion")

[Setup]
AppId={{6E0B2C57-6B0B-4C38-9D0E-2B0B8C5E7A41}
AppName=RustySteel
AppVersion={#Version}
AppPublisher=finnwasabi
; An older installation stays where it is.
DefaultDirName={localappdata}\Programs\RustySteel
PrivilegesRequired=lowest
; The sound of a single program can be recorded since this one.
MinVersion=10.0.19041
; A manual download has a visible welcome, install and finish flow. Silent updates use command-line switches.
WizardStyle=modern
DisableWelcomePage=no
DisableReadyPage=no
DisableFinishedPage=no
DisableProgramGroupPage=yes
DisableDirPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\rustysteel.exe
OutputDir={#Build}\installer
AppPublisherURL=https://github.com/finnwasabi/rustysteel
AppSupportURL=https://github.com/finnwasabi/rustysteel/issues
AppUpdatesURL=https://github.com/finnwasabi/rustysteel/releases
VersionInfoVersion={#Version}
OutputBaseFilename=RustySteel-{#Version}-setup
Compression=lzma2
SolidCompression=yes
; The program is asked to quit in PrepareToInstall instead.
CloseApplications=no

[Files]
Source: "{#Bin}\rustysteel.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\rustysteel-capture.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Bin}\rustysteel-ui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD_PARTY_CRATES.md"; DestDir: "{app}"; Flags: ignoreversion

[InstallDelete]
; The name until 0.6.5
Type: files; Name: "{userprograms}\RustySteel GG.lnk"
; Only 0.6.0 had it.
Type: files; Name: "{app}\rustysteel-speech.exe"

[Icons]
Name: "{userprograms}\RustySteel"; Filename: "{app}\rustysteel.exe"; Parameters: "--open"

[Registry]
; Written by the app when the user turns it on. Listed here only so that uninstalling removes it.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "RustySteelGG"; Flags: dontcreatekey uninsdeletevalue
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\RunOnce"; ValueType: none; ValueName: "RustySteelGG"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\rustysteel.exe"; Parameters: "--open"; Description: "Start RustySteel"; Flags: nowait postinstall skipifsilent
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

// The window is drawn by WebView2, which some PCs with Windows 10 do not have.
function HasWebView: Boolean;
var
  Version: String;
  Key: String;
begin
  Key := 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  Result := RegQueryStringValue(HKLM, 'SOFTWARE\WOW6432Node\' + Key, 'pv', Version) or RegQueryStringValue(HKCU, 'Software\' + Key, 'pv', Version);
  Result := Result and (Version <> '') and (Version <> '0.0.0.0');
end;

function GetWebView: String;
var
  Code: Integer;
begin
  Result := '';
  if HasWebView then exit;
  try
    DownloadTemporaryFile('https://go.microsoft.com/fwlink/p/?LinkId=2124703', 'webview2.exe', '', nil);
    if not Exec(ExpandConstant('{tmp}\webview2.exe'), '/silent /install', '', SW_HIDE, ewWaitUntilTerminated, Code) or not HasWebView then
      Result := 'Microsoft Edge WebView2 could not be installed. Get it from https://developer.microsoft.com/microsoft-edge/webview2 and try again.';
  except
    Result := 'Microsoft Edge WebView2 is missing and could not be downloaded: ' + GetExceptionMessage;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := GetWebView;
  if Result <> '' then exit;
  WasRunning := WasRunning or CheckForMutexes('Local\RustySteelGG');
  QuitRunning;
  if CheckForMutexes('Local\RustySteelGG') then
    Result := 'RustySteel is still running. Quit it from its icon next to the clock, then try again.';
end;

// The sound devices that the app has made need an administrator to go, so nobody is asked who has none.
procedure RemoveChannels;
var
  Devices: TArrayOfString;
  What: String;
  Code: Integer;
begin
  if UninstallSilent then exit;
  if RegGetSubkeyNames(HKLM, 'SYSTEM\CurrentControlSet\Enum\ROOT\RUSTYSTEEL', Devices) and (GetArrayLength(Devices) > 0) then
    What := 'unmake'
  // Those of Sonar stay with SteelSeries GG. When GG is gone, they are only here because of us.
  else if Exec(ExpandConstant('{app}\rustysteel.exe'), '--driver orphans', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0) then
    What := 'remove'
  else
    exit;
  if MsgBox('Remove the sound channels of RustySteel as well? Windows asks for permission.', mbConfirmation, MB_YESNO) = IDYES then
    ShellExec('runas', ExpandConstant('{app}\rustysteel.exe'), '--driver ' + What, '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  Code: Integer;
  Clean: Boolean;
begin
  if Step <> usUninstall then exit;
  QuitRunning;
  Clean := not CheckForMutexes('Local\RustySteelGG');
  if Clean and FileExists(ExpandConstant('{app}\rustysteel.exe')) then begin
    // The first --quit only requests shutdown if the app is running. Check its recovery journal again while nobody runs.
    Clean := Exec(ExpandConstant('{app}\rustysteel.exe'), '--quit-clean', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0);
  end else begin
    // Without the old executable the recovery state cannot be checked.
    Clean := False;
  end;
  if not Clean or CheckForMutexes('Local\RustySteelGG') then begin
    SuppressibleMsgBox('RustySteel could not finish shutting down or check audio recovery. Uninstall has stopped. Try again after the app has stopped and audio is restored, or repair the installation first.', mbError, MB_OK, IDOK);
    Abort;
  end;
  RemoveChannels;
end;
