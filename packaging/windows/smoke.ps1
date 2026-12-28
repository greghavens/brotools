# Install, upgrade, run and remove the package on a clean Windows computer.
# Usage: smoke.ps1 SETUP VERSION. Opens no audio device.
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'
$app = "$env:LOCALAPPDATA\Programs\Bro Tools"
$menu = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Bro Tools.lnk"
$classes = 'HKCU:\Software\Classes'
function Check($what, $ok) {
    if (-not $ok) { throw "Failed: $what" }
    Write-Host "Passed: $what"
}
function Run($file) {
    $process = Start-Process -FilePath $file -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
    Check "$(Split-Path -Leaf $file) exits cleanly" ($process.ExitCode -eq 0)
}
foreach ($pass in 'install', 'upgrade in place') {
    Run (Resolve-Path -LiteralPath $Setup).Path
    Check "$pass runs" ((& "$app\brotools.exe" --version) -eq "Bro Tools $Version")
    Check "$pass has a Start menu entry" (Test-Path -LiteralPath $menu)
    Check "$pass opens .brotools files" ((Get-Item "$classes\.brotools").GetValue('') -eq 'BroTools.Session')
    Check "$pass offers to open .ptx files" ((Get-Item "$classes\.ptx\OpenWithProgids").GetValueNames() -contains 'BroTools.ProToolsSession')
    Check "$pass uses the installed program" ((Get-Item "$classes\BroTools.Session\shell\open\command").GetValue('') -eq "`"$app\Bro Tools.exe`" `"%1`"")
    $entries = @(Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object DisplayName -eq 'Bro Tools')
    Check "$pass leaves one installed version" ($entries.Count -eq 1 -and $entries[0].DisplayVersion -eq $Version)
}
Run "$app\unins000.exe"
# The uninstaller finishes in a copy of itself.
for ($i = 0; $i -lt 60 -and (Test-Path -LiteralPath $app); $i++) { Start-Sleep -Milliseconds 500 }
Check 'uninstall removes the program' (-not (Test-Path -LiteralPath $app))
Check 'uninstall removes the Start menu entry' (-not (Test-Path -LiteralPath $menu))
foreach ($key in 'BroTools.Session', 'BroTools.ProToolsSession', '.brotools') {
    Check "uninstall removes $key" (-not (Test-Path -LiteralPath "$classes\$key"))
}
