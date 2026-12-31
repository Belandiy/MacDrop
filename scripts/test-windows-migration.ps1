# Only run on a disposable GitHub-hosted Windows runner.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:MD_RUNNER -ne 'github-hosted') {
    throw 'Requires a clean GitHub-hosted Windows runner'
}
$old = Join-Path $env:RUNNER_TEMP 'MacDrop-Setup-2.3.8.exe'
$setup = @(Get-ChildItem src-tauri/target/release/bundle/nsis/*-setup.exe)
if ($setup.Count -ne 1) { throw 'Expected one NSIS installer' }
$dir = Join-Path $env:LOCALAPPDATA 'Programs\MacDrop'
$settings = Join-Path $env:APPDATA 'MacDrop\settings.json'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
$legacy = "$key\9ce2a3ff-05ac-556f-8451-30be86a7bed4"
if ((Test-Path $dir) -or (Test-Path $settings) -or (Test-Path "$key\MacDrop")) { throw 'Runner not clean' }
Invoke-WebRequest 'https://github.com/Belandiy/MacDrop/releases/download/v2.3.8/MacDrop-Setup-2.3.8.exe' -OutFile $old
if ((Get-FileHash $old).Hash -ne 'afaa33caaefb4e7e260338f75e5871597e0758f87788f05b6732bd6fa19072b0') { throw 'Unexpected Electron installer' }
function Invoke-Installer($File, $Flags) {
    $process = Start-Process -FilePath $File -ArgumentList $Flags -PassThru -Wait
    if ($process.ExitCode -ne 0) { throw "$File returned $($process.ExitCode)" }
}
Invoke-Installer $old '/S /currentuser'
Get-ItemProperty "$key\*" | Where-Object DisplayName -Like 'MacDrop*' | Format-List PSChildName,DisplayName,UninstallString
if (!(Test-Path "$dir\resources\app.asar") -or !(Test-Path $legacy)) { throw 'Expected Electron installation missing' }
New-Item -ItemType Directory -Force (Split-Path $settings) | Out-Null
Set-Content $settings '{"deviceId":"PC-1234","pairedDevices":[{"id":"MAC-1234"}]}'
$hash = (Get-FileHash $settings).Hash
Invoke-Installer $setup[0].FullName '/S --updated'
$entries = @(Get-ItemProperty "$key\*" | Where-Object DisplayName -Like 'MacDrop*')
$entries | Format-List PSChildName,DisplayName,InstallLocation,DisplayVersion
if ($entries.Count -ne 1 -or $entries[0].PSChildName -ne 'MacDrop') { throw 'Expected exactly one Tauri entry' }
if ((Test-Path $legacy) -or (Test-Path "$dir\resources\app.asar") -or (Test-Path "$dir\Uninstall MacDrop.exe")) { throw 'Electron remains' }
if (Test-Path "$env:LOCALAPPDATA\MacDrop\macdrop.exe") { throw 'Second copy installed' }
if ((Get-FileHash "$dir\macdrop.exe").Hash -ne (Get-FileHash src-tauri/target/release/macdrop.exe).Hash) { throw 'Wrong executable' }
if ((Get-FileHash $settings).Hash -ne $hash) { throw 'User settings changed' }
Write-Host 'Verified in-place migration and settings preservation'
