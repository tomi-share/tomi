# Installs, updates and uninstalls Tomi for real, and checks the `tomi` command that comes with it (docs/RELEASES.md).
#
#   test-windows-installer.ps1 -Installer <...-setup.exe> -Version X.Y.Z
#
# FOR A THROWAWAY MACHINE ONLY (the `windows-installer` job of ci.yml): it changes the PATH of the current user, overwrites
# the settings of Tomi and uninstalls it. It refuses to run outside GitHub Actions.
param(
  [Parameter(Mandatory)] [string] $Installer,
  [Parameter(Mandatory)] [string] $Version
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'This script is for a throwaway CI machine: it would alter your own Tomi and PATH.' }

$installDir = Join-Path $env:LOCALAPPDATA 'Tomi'
$app = Join-Path $installDir 'tomi-windows.exe'
$bin = Join-Path $installDir 'bin'
$tool = Join-Path $bin 'tomi.exe'
$settings = Join-Path $env:APPDATA 'eu.shaffe.tomi\settings.json'

function Assert([bool] $condition, [string] $what) {
  if (-not $condition) { throw "FAILED: $what" }
  Write-Host "ok: $what"
}

# The PATH of the user as stored: variables not expanded, with its type.
function Get-UserPath {
  $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
  try {
    $value = $key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    if ($null -eq $value) { return 'none' }
    return "$($key.GetValueKind('Path'))|$value"
  } finally { $key.Close() }
}

function Wait-Until([scriptblock] $condition, [string] $what, [int] $seconds = 60) {
  $end = (Get-Date).AddSeconds($seconds)
  while (-not (& $condition)) {
    if ((Get-Date) -gt $end) { throw "FAILED (after $seconds s): $what. PATH: $(Get-UserPath)" }
    Start-Sleep -Milliseconds 500
  }
  Write-Host "ok: $what"
}

function Invoke-Setup([string] $exe, [string[]] $arguments) {
  $process = Start-Process -FilePath $exe -ArgumentList $arguments -PassThru -Wait
  Assert ($process.ExitCode -eq 0) "$(Split-Path $exe -Leaf) $arguments exits with 0 (got $($process.ExitCode))"
}

function Set-CommandLine([bool] $on) {
  New-Item -ItemType Directory -Force (Split-Path $settings) | Out-Null
  @{ cliEnabled = $on; autostart = $false; autostartInitialised = $true } | ConvertTo-Json | Set-Content $settings -Encoding utf8NoBOM
}

function Stop-Tomi {
  Get-Process tomi-windows -ErrorAction SilentlyContinue | Stop-Process -Force
  Wait-Until { -not (Get-Process tomi-windows -ErrorAction SilentlyContinue) } 'the app is closed'
}

# A `tomi` that waits for its standard input: its file is in use.
function Start-WaitingTool {
  $info = [System.Diagnostics.ProcessStartInfo]::new($tool, 'send -')
  $info.RedirectStandardInput = $true
  $info.UseShellExecute = $false
  # Not the folder of the tool: a working directory cannot be removed either.
  $info.WorkingDirectory = $env:SystemRoot
  $process = [System.Diagnostics.Process]::Start($info)
  Start-Sleep -Seconds 1
  Assert (-not $process.HasExited) 'a tomi is waiting in a terminal'
  return $process
}

# A PATH longer than what NSIS can read (1024), with a variable, a duplicate, an empty entry and a final `;`.
$long = '%USERPROFILE%\mine;C:\twice;;C:\twice;' + ((0..149 | ForEach-Object { "C:\tools\{0:d5}" -f $_ }) -join ';') + ';'
$key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
$key.SetValue('Path', $long, [Microsoft.Win32.RegistryValueKind]::ExpandString)
$key.Close()
$before = Get-UserPath
$with = "ExpandString|$long$bin;"

Write-Host '--- Install: the tool is there, the PATH is not touched'
Invoke-Setup $Installer @('/S')
Assert (Test-Path $tool) 'tomi.exe is installed'
$said = & $tool version
Assert ($said -match "^tomi $([regex]::Escape($Version)) ") "tomi version says $Version ($said)"
Assert ((Get-UserPath) -ceq $before) 'the PATH is unchanged after the installation'
& $tool status 2>$null
Assert ($LASTEXITCODE -eq 1) 'tomi reaches nothing while the app is not running'

Write-Host '--- Option off (default): still nothing'
Start-Process $app
Wait-Until { Test-Path (Join-Path $env:LOCALAPPDATA 'eu.shaffe.tomi') } 'the app has started'
Start-Sleep -Seconds 5
Assert ((Get-UserPath) -ceq $before) 'the PATH is unchanged while the option is off'
& $tool status 2>$null
Assert ($LASTEXITCODE -eq 1) 'the channel is closed while the option is off'
Stop-Tomi

Write-Host '--- Option on: the PATH gains the folder, the command answers'
Set-CommandLine $true
Start-Process $app
Wait-Until { (Get-UserPath) -ceq $with } 'the folder is at the end of the PATH, the rest is intact'
Wait-Until { (& $tool status 2>$null) -match "^Tomi $([regex]::Escape($Version)) is running" } 'tomi status reaches the app'
Stop-Tomi

Write-Host '--- Update while a tomi is running: the choice is kept'
$waiting = Start-WaitingTool
Invoke-Setup $Installer @('/S', '/UPDATE')
Assert (-not $waiting.HasExited) 'the waiting tomi was not killed'
Assert ((& $tool version) -match "^tomi $([regex]::Escape($Version)) ") 'the new tomi.exe works'
Assert ((Get-ChildItem $bin).Count -eq 1) 'nothing else is left in its folder'
Assert ((Get-UserPath) -ceq $with) 'the PATH is kept by the update'
$waiting.Kill(); $waiting.WaitForExit()

Write-Host '--- Option off again: exactly the PATH of before'
Set-CommandLine $false
Start-Process $app
Wait-Until { (Get-UserPath) -ceq $before } 'the PATH is back to what it was'
Stop-Tomi

Write-Host '--- Uninstall with the option on, while a tomi is running: nothing is left'
Set-CommandLine $true
Start-Process $app
Wait-Until { (Get-UserPath) -ceq $with } 'the folder is on the PATH'
Stop-Tomi
$waiting = Start-WaitingTool
Invoke-Setup (Join-Path $installDir 'uninstall.exe') @('/S')
# The uninstaller runs from a copy of itself: it may outlive the process that was awaited.
Wait-Until { -not (Test-Path $installDir) } 'the folder of the app is gone'
Wait-Until { (Get-UserPath) -ceq $before } 'the PATH is back to what it was'
$waiting.Kill(); $waiting.WaitForExit()
Write-Host 'All good.'
exit 0
