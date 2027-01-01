# Installs into a scratch folder, checks upgrade while running and a clean uninstall. Refuses to run next to a real install.
# Takes the newest installer of the build, or exactly the one given as a full path with -Setup.
param([Parameter(Mandatory)][string]$Scratch, [string]$Build = "$PSScriptRoot\..\target", [string]$Setup)
$ErrorActionPreference = 'Stop'
$uninst = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6E0B2C57-6B0B-4C38-9D0E-2B0B8C5E7A41}_is1'
if ((Test-Path $uninst) -or (Get-Process rustysteel -ErrorAction SilentlyContinue)) { throw 'RustySteel is already installed or running' }
if (-not $Setup) { $Setup = (Get-Item "$Build\installer\*-setup.exe" | Sort-Object LastWriteTime | Select-Object -Last 1).FullName }
$dir = Join-Path $Scratch 'app'; $env:RUSTYSTEEL_DATA = Join-Path $Scratch 'data'
New-Item -ItemType Directory -Force $env:RUSTYSTEEL_DATA | Out-Null
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$bad = 0
function Check($what, $ok) { if ($ok) { "ok    $what" } else { "FAIL  $what"; $script:bad++ } }
function Setup { $p = Start-Process $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR=`"$dir`"" -PassThru -Wait; $p.ExitCode }
# A downloaded setup must show a wizard and wait for the user, without the silent flags used below.
$wizard = Start-Process $setup "/NORESTART /DIR=`"$dir`"" -PassThru
$shown = $false
try {
  for ($i = 0; $i -lt 30 -and -not $wizard.HasExited; $i++) {
    # Inno Setup's loader can spawn a temporary installer child that owns the wizard.
    $ids = @($wizard.Id) + @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($wizard.Id)" | ForEach-Object ProcessId)
    $window = Get-Process -Id $ids -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 -and $_.MainWindowTitle -like '*RustySteel*' }
    if ($window) { $shown = $true; break }
    Start-Sleep 1
  }
  Check 'manual setup displays a wizard' $shown
  Check 'manual setup waits for the user' (-not (Test-Path $uninst) -and -not (Test-Path "$dir\rustysteel.exe"))
} finally {
  # Stop only this test installer and its children before the separate silent-install test.
  if (-not $wizard.HasExited) { & taskkill.exe /PID $wizard.Id /T /F | Out-Null; $wizard.WaitForExit() }
}
if ($bad) { exit $bad }
Check 'installs' ((Setup) -eq 0 -and (Test-Path "$dir\rustysteel.exe") -and (Test-Path "$dir\rustysteel-ui.exe"))
Check 'silent fresh install stays quiet' (-not (Get-Process rustysteel, rustysteel-ui -ErrorAction SilentlyContinue))
# An unfinished recovery must stop uninstallation before its files and recovery path are removed.
# The fixture is a stand-in in this CI scratch installation; it never touches audio devices.
$realExe = Join-Path $Scratch 'rustysteel-real.exe'
$fixture = Join-Path $Scratch 'uninstall-recovery-fixture.rs'
$stub = Join-Path $Scratch 'uninstall-recovery-fixture.exe'
if (Test-Path "$env:RUSTYSTEEL_DATA\uninstall-recovery-check.called") { throw 'Recovery fixture requires fresh scratch data' }
@"
fn main() {
    if std::env::args().any(|a| a == "--quit-clean") {
        let dir = std::path::PathBuf::from(std::env::var_os("RUSTYSTEEL_DATA").unwrap());
        std::fs::write(dir.join("uninstall-recovery-check.called"), b"checked").unwrap();
        std::process::exit(1);
    }
}
"@ | Set-Content $fixture -Encoding UTF8
& rustc --edition=2021 $fixture -o $stub
if ($LASTEXITCODE -ne 0) { throw 'Cannot build recovery fixture' }
Move-Item -LiteralPath "$dir\rustysteel.exe" -Destination $realExe
try {
  Copy-Item -LiteralPath $stub -Destination "$dir\rustysteel.exe"
  $rejected = Start-Process "$dir\unins000.exe" '/VERYSILENT /SUPPRESSMSGBOXES' -Wait -PassThru
  Check 'uninstall called the recovery check' (Test-Path "$env:RUSTYSTEEL_DATA\uninstall-recovery-check.called")
  Check 'uninstall refuses unresolved recovery' ($rejected.ExitCode -ne 0)
  Check 'uninstall keeps recovery executable and registration' ((Test-Path "$dir\rustysteel.exe") -and (Test-Path "$dir\unins000.exe") -and (Test-Path $uninst))
} finally {
  if (Test-Path $dir) { Copy-Item -LiteralPath $realExe -Destination "$dir\rustysteel.exe" -Force }
}
if ($bad) { exit $bad }
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'RustySteel.lnk'
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
Check 'Start menu opens the window' ($link.Arguments -eq '--open')
# The manual installer uses the same flag. Keep the test window out of the way on the runner.
$env:RUSTYSTEEL_UNSEEN = '1'
Start-Process "$dir\rustysteel.exe" '--open'
for ($i = 0; $i -lt 20 -and -not (Get-Process rustysteel-ui -ErrorAction SilentlyContinue | Where-Object MainWindowHandle); $i++) { Start-Sleep 1 }
Check 'manual start opens the window on first launch' ([bool](Get-Process rustysteel-ui -ErrorAction SilentlyContinue | Where-Object MainWindowHandle))
Start-Process "$dir\rustysteel.exe" '--quit' -Wait
for ($i = 0; $i -lt 20 -and (Get-Process rustysteel, rustysteel-ui, rustysteel-capture -ErrorAction SilentlyContinue); $i++) { Start-Sleep 1 }
Check 'manual launch quits cleanly' (-not (Get-Process rustysteel, rustysteel-ui, rustysteel-capture -ErrorAction SilentlyContinue))
Set-Content "$env:RUSTYSTEEL_DATA\config.toml" "[general]`nstart_with_windows = true"
Start-Process "$dir\rustysteel.exe"; Start-Sleep 2
Check 'runs with its capture process' (@(Get-Process rustysteel, rustysteel-capture -ErrorAction SilentlyContinue).Count -eq 2)
Check 'background start does not open a window' (-not (Get-Process rustysteel-ui -ErrorAction SilentlyContinue))
Check 'starts with Windows' ((Get-ItemProperty $run).RustySteelGG -eq "`"$dir\rustysteel.exe`"")
$before = (Get-Process rustysteel).Id
Check 'upgrades while running' ((Setup) -eq 0)
# The installer starts it again when it was running.
for ($i = 0; $i -lt 20 -and -not (Get-Process rustysteel -ErrorAction SilentlyContinue); $i++) { Start-Sleep 1 }
$after = (Get-Process rustysteel -ErrorAction SilentlyContinue).Id
Check 'comes back after the upgrade' ($after -and -not ($after | Where-Object { $_ -in $before }))
Start-Sleep 2
Start-Process "$dir\unins000.exe" '/VERYSILENT /SUPPRESSMSGBOXES' -Wait; Start-Sleep 3
Check 'uninstall stops it' (-not (Get-Process rustysteel, rustysteel-capture -ErrorAction SilentlyContinue))
Check 'uninstall removes the files' (-not (Test-Path $dir))
Check 'uninstall removes autostart' ($null -eq (Get-ItemProperty $run).RustySteelGG)
Check 'uninstall removes the shortcut' (-not (Test-Path "$([Environment]::GetFolderPath('Programs'))\RustySteel.lnk"))
Check 'uninstall keeps the settings' (Test-Path "$env:RUSTYSTEEL_DATA\config.toml")
exit $bad
