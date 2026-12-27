# Installs into a scratch folder, checks upgrade while running and a clean uninstall. Refuses to run next to a real install.
param([Parameter(Mandatory)][string]$Scratch, [string]$Build = "$PSScriptRoot\..\target")
$ErrorActionPreference = 'Stop'
$uninst = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6E0B2C57-6B0B-4C38-9D0E-2B0B8C5E7A41}_is1'
if ((Test-Path $uninst) -or (Get-Process rustysteel -ErrorAction SilentlyContinue)) { throw 'RustySteel is already installed or running' }
$setup = (Get-Item "$Build\installer\*-setup.exe" | Sort-Object LastWriteTime | Select-Object -Last 1).FullName
$dir = Join-Path $Scratch 'app'; $env:RUSTYSTEEL_DATA = Join-Path $Scratch 'data'
New-Item -ItemType Directory -Force $env:RUSTYSTEEL_DATA | Out-Null
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$bad = 0
function Check($what, $ok) { if ($ok) { "ok    $what" } else { "FAIL  $what"; $script:bad++ } }
function Setup { $p = Start-Process $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR=`"$dir`"" -PassThru -Wait; $p.ExitCode }
Check 'installs' ((Setup) -eq 0 -and (Test-Path "$dir\rustysteel.exe") -and (Test-Path "$dir\rustysteel-ui.exe"))
Set-Content "$env:RUSTYSTEEL_DATA\config.toml" "[general]`nstart_with_windows = true"
Start-Process "$dir\rustysteel.exe"; Start-Sleep 2
Check 'runs with its capture process' (@(Get-Process rustysteel, rustysteel-capture -ErrorAction SilentlyContinue).Count -eq 2)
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
