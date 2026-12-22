# Installs still on Windows for one person. No administrator is needed.
#
#   install.ps1            put the programs next to this script in place, and add still to the Start menu
#   install.ps1 -Update    get the newest version, then do the same. "update still" in the app runs this
#                          A copy that was built here is built again, and any other is downloaded
#   install.ps1 -Remove    take still off this PC. Your messages stay
#   install.ps1 -Remove -Messages    and delete the messages, logins, and keys too. There is no undo
#
# -App N is for still itself: the number of the copy that asked, which is closed and opened again.
param([switch]$Update, [switch]$Remove, [switch]$Messages, [int]$App = 0)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$home_ = Join-Path $env:LOCALAPPDATA 'Programs\still'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'still.lnk'
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\still'
$log = Join-Path $env:TEMP 'still-update.log'
$site = 'https://github.com/P-Sivakumaran/still/releases/latest/download'
$zip = 'still-windows-x64.zip'
$needed = @('still.exe', 'still-app.exe', 'still-whatsapp.exe', 'still-instagram.exe', 'still-messenger.exe', 'still-signal.exe', 'still-simplex.exe', 'simplex-chat.exe', 'libcrypto-3-x64.dll', 'install.ps1')

function Stop-Still {
    if ($App) { Stop-Process -Id $App -Force -ErrorAction SilentlyContinue }
    for ($i = 0; $i -lt 60; $i++) {
        $open = @(Get-Process | Where-Object { $_.Path -and $_.Path.StartsWith("$home_\", 'OrdinalIgnoreCase') })
        if (!$open) { return }
        $open | Stop-Process -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 250
    }
    throw 'still is open and does not close'
}

function Install-From([string]$from) {
    foreach ($name in $needed) {
        if (!(Test-Path (Join-Path $from $name))) { throw "$name is missing in $from" }
    }
    $new = "$home_.new"
    $old = "$home_.old"
    foreach ($folder in $new, $old) { if (Test-Path $folder) { Remove-Item $folder -Recurse -Force } }
    New-Item $new -ItemType Directory -Force | Out-Null
    Get-ChildItem $from -File | Copy-Item -Destination $new
    # The download was checked. Without this, Windows asks about each program again.
    Get-ChildItem $new -File | Unblock-File
    # The new copy is complete. Close the one that is open, then put it in place.
    Stop-Still
    if (Test-Path $home_) { Move-Item $home_ $old }
    try { Move-Item $new $home_ }
    catch {
        if (Test-Path $old) { Move-Item $old $home_ }
        throw
    }
    if (Test-Path $old) { Remove-Item $old -Recurse -Force -ErrorAction SilentlyContinue }

    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
    $link.TargetPath = Join-Path $home_ 'still-app.exe'
    $link.WorkingDirectory = $env:USERPROFILE
    $link.Description = 'All your chats, in pixels'
    $link.Save()

    $version = (Get-Item (Join-Path $home_ 'still-app.exe')).VersionInfo.ProductVersion
    $remove = "powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"$home_\install.ps1`" -Remove"
    New-Item $entry -Force | Out-Null
    $about = @{ DisplayName = 'still'; DisplayVersion = $version; DisplayIcon = "$home_\still-app.exe"; Publisher = 'still'; InstallLocation = $home_; UninstallString = $remove }
    foreach ($name in $about.Keys) { Set-ItemProperty $entry $name $about[$name] }
    foreach ($name in 'NoModify', 'NoRepair') { Set-ItemProperty $entry $name 1 -Type DWord }
    Write-Output "installed in $home_"
}

function Build-Again([string]$source) {
    $git = @("$env:ProgramFiles\Git\bin\bash.exe", "$env:LOCALAPPDATA\Programs\Git\bin\bash.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (!$git) { throw 'Git for Windows is needed to build still' }
    Push-Location $source
    # What a build prints as it goes is not an error.
    $ErrorActionPreference = 'Continue'
    & $git -lc 'scripts/build-windows.sh' 2>&1 | ForEach-Object { "$_" } | Out-Host
    $worked = $LASTEXITCODE -eq 0
    $ErrorActionPreference = 'Stop'
    Pop-Location
    if (!$worked) { throw 'the build failed' }
    Join-Path $source 'client\target\release\still-windows-x64'
}

function Get-Newest {
    $folder = Join-Path $env:TEMP "still-$([Guid]::NewGuid().ToString('N'))"
    New-Item $folder -ItemType Directory | Out-Null
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    foreach ($name in $zip, "$zip.sha256") { Invoke-WebRequest "$site/$name" -OutFile (Join-Path $folder $name) -UseBasicParsing }
    $said = ((Get-Content (Join-Path $folder "$zip.sha256") -Raw).Trim() -split '\s+')[0]
    $is = (Get-FileHash (Join-Path $folder $zip) -Algorithm SHA256).Hash
    if ($said -ne $is) { throw 'the download is damaged' }
    Expand-Archive (Join-Path $folder $zip) (Join-Path $folder 'still')
    $folder
}

function Remove-Still {
    Stop-Still
    $program = Join-Path $home_ 'still.exe'
    # Windows keeps a small folder for each sandbox.
    if (Test-Path $program) { & $program --remove-sandboxes }
    foreach ($path in $shortcut, $entry) { if (Test-Path $path) { Remove-Item $path -Recurse -Force } }
    if ($Messages) {
        $data = Join-Path $env:LOCALAPPDATA 'still'
        if (Test-Path $data) { Remove-Item $data -Recurse -Force }
        foreach ($name in 'messages', 'whatsapp', 'instagram', 'messenger', 'signal', 'simplex') { cmdkey /delete:"still.$name" | Out-Null }
    }
    # This script is in the folder, and PowerShell has read all of it.
    if (Test-Path $home_) { Remove-Item $home_ -Recurse -Force }
    if ($Messages) { Write-Output 'still and its messages are gone. Unlink it on your phone too' }
    else { Write-Output "still is gone. Your messages are still in $env:LOCALAPPDATA\still" }
}

try {
    if ($Remove) { Remove-Still; exit 0 }
    if ($Update) {
        Start-Transcript $log -Append | Out-Null
        $source = Join-Path $PSScriptRoot 'source.txt'
        $source = if (Test-Path $source) { (Get-Content $source -Raw).Trim() }
        if ($source -and (Test-Path (Join-Path $source 'scripts\build-windows.sh'))) { Install-From (Build-Again $source) }
        else {
            $folder = Get-Newest
            try { Install-From (Join-Path $folder 'still') } finally { Remove-Item $folder -Recurse -Force -ErrorAction SilentlyContinue }
        }
    }
    else { Install-From $PSScriptRoot }
    if ($App -or !$Update) { Start-Process $shortcut }
    exit 0
}
catch {
    Write-Output "still: $_"
    # Whoever asked from the app was closed only if the new copy was complete.
    if ($App -and !(Get-Process -Id $App -ErrorAction SilentlyContinue) -and (Test-Path $shortcut)) { Start-Process $shortcut }
    # Opened from File Explorer, the window would close before anyone could read that.
    if (!$App -and !$env:GITHUB_ACTIONS) { Read-Host 'Press enter to close' | Out-Null }
    exit 1
}
finally { if ($Update) { Stop-Transcript -ErrorAction SilentlyContinue | Out-Null } }
