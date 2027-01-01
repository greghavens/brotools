# Install, upgrade, run and remove the package on a clean Windows computer.
# Usage: smoke.ps1 SETUP VERSION [MESA]. Opens no audio device. MESA is a folder with
# Mesa's opengl32.dll and libgallium_wgl.dll, for a computer without a graphics driver.
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Version, [string]$Mesa)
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
$ptxId = 'BroTools.PtxSession'
$previous = 'BroTools.PreviousSession'
foreach ($pass in 'install', 'upgrade in place') {
    if ($pass -eq 'upgrade in place') {
        # Emulate an older installation with a different PTX identifier.
        Check 'the test identifier is free' (-not (Test-Path "$classes\$previous"))
        Rename-Item -LiteralPath "$classes\$ptxId" -NewName $previous
        Rename-ItemProperty -LiteralPath "$classes\.ptx\OpenWithProgids" -Name $ptxId -NewName $previous
        $ptxId = $previous
    }
    Run (Resolve-Path -LiteralPath $Setup).Path
    Check "$pass runs" ((& "$app\brotools.exe" --version) -eq "Bro Tools $Version")
    # Alone it only says that Bro Tools has to start it, so it runs here.
    $told = "$env:TEMP\brotools-helper.txt"
    Start-Process -FilePath "$app\brotools-plugin-helper.exe" -NoNewWindow -Wait -RedirectStandardError $told
    Check "$pass has the plug-in helper" ((Get-Content -Raw $told) -match 'only Bro Tools')
    Check "$pass has a Start menu entry" (Test-Path -LiteralPath $menu)
    Check "$pass opens .brotools files" ((Get-Item "$classes\.brotools").GetValue('') -eq 'BroTools.Session')
    Check "$pass offers to open .ptx files" ((Get-Item "$classes\.ptx\OpenWithProgids").GetValueNames() -contains $ptxId)
    $ptxIds = @((Get-Item "$classes\.ptx\OpenWithProgids").GetValueNames() | Where-Object { $_ -like 'BroTools.*Session' })
    Check "$pass has one PTX registration" ($ptxIds.Count -eq 1)
    Check "$pass uses the installed program" ((Get-Item "$classes\BroTools.Session\shell\open\command").GetValue('') -eq "`"$app\Bro Tools.exe`" `"%1`"")
    $entries = @(Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object DisplayName -eq 'Bro Tools')
    Check "$pass leaves one installed version" ($entries.Count -eq 1 -and $entries[0].DisplayVersion -eq $Version)
}
# Open the app from the Start menu entry and wait for its window.
$drivers = @()
if ($Mesa) {
    $env:GALLIUM_DRIVER = 'llvmpipe'
    foreach ($name in 'opengl32.dll', 'libgallium_wgl.dll') {
        Copy-Item -LiteralPath (Join-Path $Mesa $name) -Destination $app
        $drivers += "$app\$name"
    }
}
# Looks for no plug-ins on this computer. A path that is not whole names no folder.
$env:BROTOOLS_CLAP_FOLDERS = 'none'
Start-Process -FilePath $menu
$window = $null
for ($i = 0; $i -lt 120 -and -not $window; $i++) {
    Start-Sleep -Milliseconds 500
    $window = Get-Process brotools -ErrorAction SilentlyContinue | Where-Object MainWindowTitle -like '*Bro Tools*'
}
Check 'the Start menu entry opens the window' $window
Start-Sleep -Seconds 3
$window.Refresh()
Check 'the window responds' (-not $window.HasExited -and $window.Responding)
[void]$window.CloseMainWindow()
Check 'the window closes' ($window.WaitForExit(20000))
for ($i = 0; $i -lt 40 -and (Get-Process 'Bro Tools' -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Milliseconds 500 }
Check 'the launcher exits with it' (-not (Get-Process 'Bro Tools' -ErrorAction SilentlyContinue))
foreach ($file in $drivers) { Remove-Item -LiteralPath $file }

Run "$app\unins000.exe"
# The uninstaller finishes in a copy of itself.
for ($i = 0; $i -lt 60 -and (Test-Path -LiteralPath $app); $i++) { Start-Sleep -Milliseconds 500 }
Check 'uninstall removes the program' (-not (Test-Path -LiteralPath $app))
Check 'uninstall removes the Start menu entry' (-not (Test-Path -LiteralPath $menu))
foreach ($key in 'BroTools.Session', 'BroTools.PtxSession', $previous, '.brotools') {
    Check "uninstall removes $key" (-not (Test-Path -LiteralPath "$classes\$key"))
}
