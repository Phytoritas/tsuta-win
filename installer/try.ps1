# This changes the current user's folder associations and startup settings.
# Run only in the release job on a disposable Windows runner.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or !$env:RUNNER_TEMP -or $env:TSUTA_HOME -or
    $env:TRELLIS_HOME -or $env:TRELLIS_TEST_PIPE) {
    throw 'This test requires a fresh GitHub-hosted Windows runner.'
}

$root = Split-Path $PSScriptRoot
$setup = Join-Path $root 'dist\Tsuta-Win-Setup.exe'
$version = & (Join-Path $PSScriptRoot 'version.ps1')
$old = Join-Path $env:LOCALAPPDATA 'Programs\Tsuta Trellis'
$fresh = Join-Path $env:LOCALAPPDATA 'Programs\Tsuta Win'
$winData = Join-Path $env:LOCALAPPDATA 'Tsuta Win'
$trellisData = Join-Path $env:APPDATA 'Tsuta Trellis'
$settings = Join-Path $trellisData 'settings.json'
$start = [Environment]::GetFolderPath('Programs')
$winLink = Join-Path $start 'Tsuta Win.lnk'
$trellisLink = Join-Path $start 'Tsuta Trellis.lnk'
$toolsMenu = Join-Path $start 'Tsuta Tools'
$desktop = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Tsuta Win.lnk'
$links = New-Object -ComObject WScript.Shell
$current = 'Software\Microsoft\Windows\CurrentVersion'
$run = "$current\Run"
$approved = "$current\Explorer\StartupApproved\Run"
$entry = "$current\Uninstall\{5B0C2C52-3F0B-4B0E-9C5E-7D3A6E1F42B8}_is1"
$textTypes = '.txt', '.md', '.markdown', '.log'
$notepad = 'Tsuta.Win.notepad'
$capabilities = 'Software\Tsuta Win\notepad\Capabilities'
$registered = 'Software\RegisteredApplications'
$winPaths = "$current\App Paths\tsuta-win.exe"
$trellisPaths = "$current\App Paths\tsuta-trellis.exe"
$shortcut = 'Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command'
$quiet = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
$trial = '--trial', '--no-keys'

function Get-Value([string] $Key, [string] $Name = '') {
    [Microsoft.Win32.Registry]::GetValue("HKEY_CURRENT_USER\$Key", $Name, $null)
}

function Get-TextDefaults {
    foreach ($type in $textTypes) {
        $choice = "$current\Explorer\FileExts\$type\UserChoice"
        [ordered]@{
            type = $type
            default = Get-Value "Software\Classes\$type"
            progId = Get-Value $choice 'ProgId'
            hash = Get-Value $choice 'Hash'
        } | ConvertTo-Json -Compress
    }
}

function Test-OpenWith([string] $Type) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Software\Classes\$Type\OpenWithProgids")
    if (!$key) { return $false }
    try { return $key.GetValueNames() -contains $notepad }
    finally { $key.Dispose() }
}

function Get-Associations {
    foreach ($kind in 'Directory', 'Drive') {
        $key = "Software\Classes\$kind\shell"
        [ordered]@{
            default = Get-Value $key
            verb = Test-Path -LiteralPath "HKCU:\$key\Tsuta.Trellis"
            command = Get-Value "$key\Tsuta.Trellis\command"
        } | ConvertTo-Json -Compress
    }
    [ordered]@{
        shortcut = Get-Value $shortcut
        delegate = Get-Value $shortcut 'DelegateExecute'
    } | ConvertTo-Json -Compress
}

function Test-Clean {
    if (Get-Process -Name tsuta-win, tsuta-trellis -ErrorAction Ignore) { return $false }
    if ((Get-Value $registered 'Tsuta Notepad') -or (Test-Path -LiteralPath "HKCU:\Software\Classes\$notepad") -or
        (Test-Path -LiteralPath "HKCU:\$capabilities") -or (Get-Value 'Software\Tsuta Win\Components' 'State')) { return $false }
    foreach ($type in $textTypes) { if (Test-OpenWith $type) { return $false } }
    foreach ($path in $old, $fresh, $winLink, $trellisLink, $toolsMenu, $desktop, "HKCU:\$entry", "HKCU:\$winPaths", "HKCU:\$trellisPaths") {
        if (Test-Path -LiteralPath $path) { return $false }
    }
    foreach ($name in 'Tsuta Win', 'Tsuta Trellis') {
        if ($null -ne (Get-Value $run $name) -or $null -ne (Get-Value $approved $name)) { return $false }
    }
    return ($null -eq (Get-Value 'Software\Tsuta Trellis' 'Windows integration'))
}

function Wait-Until([string] $What, [scriptblock] $Test) {
    foreach ($turn in 1..150) {
        if (& $Test) { Write-Output "Checked $What"; return }
        Start-Sleep -Milliseconds 200
    }
    throw "Did not see $What."
}

function Wait-Checked([Diagnostics.Process] $Process, [int] $Expected = 0) {
    $file = $Process.StartInfo.FileName
    if (!$Process.WaitForExit(120000)) { throw "$file timed out." }
    if ($Process.ExitCode -ne $Expected) { throw "$file exited with $($Process.ExitCode), expected $Expected." }
}

function Invoke-Checked([string] $File, [string[]] $Options, [int] $Expected = 0) {
    # Start-Process -Wait also waits for any programs restarted by the installer.
    $info = [Diagnostics.ProcessStartInfo]::new($File)
    $info.UseShellExecute = $false
    foreach ($option in $Options) { $info.ArgumentList.Add($option) }
    Wait-Checked ([Diagnostics.Process]::Start($info)) $Expected
}

# Both programs enter serve_pages before claiming their mutex. Keep the input pipe open until the check is done.
function Start-Reader([string] $File) {
    $info = [Diagnostics.ProcessStartInfo]::new($File, '--trellis-page-reader-v1')
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $reader = [Diagnostics.Process]::Start($info)
    if ($reader.WaitForExit(200)) { throw "$File did not wait for a page request." }
    return $reader
}

function Stop-Reader([Diagnostics.Process] $Reader) {
    $Reader.StandardInput.Close()
    Wait-Checked $Reader
}

function Update-WithReaders([string[]] $Programs) {
    $readers = @()
    $hashes = @{}
    try {
        foreach ($program in $Programs) {
            $hashes[$program] = (Get-FileHash -LiteralPath $program).Hash
            $readers += Start-Reader $program
        }
        Invoke-Checked $setup $quiet
        Confirm-Install $old $false
        if ($readers.HasExited -contains $true) { throw 'A reader ended before the update finished.' }
        foreach ($program in $Programs) {
            $pattern = (Split-Path -Leaf $program) + '-*.old'
            $copies = @(Get-ChildItem -LiteralPath $old -Filter $pattern -File)
            if ($copies.Count -ne 1 -or (Get-FileHash -LiteralPath $copies[0].FullName).Hash -ne $hashes[$program]) {
                throw "Expected one held copy of $program and no copies from earlier updates."
            }
        }
    } finally {
        foreach ($reader in $readers) { Stop-Reader $reader }
    }
}

function Test-Shortcut([string] $Link, [string] $Target) {
    (Test-Path -LiteralPath $Link) -and $links.CreateShortcut($Link).TargetPath -eq $Target
}

function Confirm-Notepad([string] $Folder) {
    $tools = Join-Path $Folder 'tsuta-tools.exe'
    $class = "Software\Classes\$notepad"
    if ((Get-Value $entry 'InstallLocation').TrimEnd('\') -ine $Folder -or
        (Get-Value $registered 'Tsuta Notepad') -cne $capabilities -or
        (Get-Value "$class\shell\open\command") -ine ('"' + $tools + '" notepad "%1"') -or
        (Get-Value "$class\DefaultIcon") -ine ('"' + $tools + '",-101')) { throw 'Incorrect Setup Notepad registration.' }
    $types = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("$capabilities\FileAssociations")
    if (!$types) { throw 'Setup did not register Tsuta Notepad.' }
    try {
        if (Compare-Object $textTypes $types.GetValueNames() -CaseSensitive) { throw 'Unexpected Notepad file types.' }
        foreach ($type in $textTypes) {
            if ($types.GetValue($type) -cne $notepad -or !(Test-OpenWith $type)) { throw "Missing Notepad handler for $type." }
        }
    } finally { $types.Dispose() }
    if (Compare-Object $textBefore @(Get-TextDefaults) -CaseSensitive) { throw 'Setup changed a default text editor.' }
    # The clean runner has not chosen Tsuta. Probe only, never launch Settings.
    Invoke-Checked (Join-Path $Folder 'tsuta-win.exe') '--offer-notepad'
}

function Confirm-Install([string] $Folder, [bool] $Startup) {
    $win = Join-Path $Folder 'tsuta-win.exe'
    $trellis = Join-Path $Folder 'tsuta-trellis.exe'
    foreach ($file in $win, $trellis, (Join-Path $Folder 'tsuta-tools.exe'), (Join-Path $Folder 'tsuta-components.exe')) {
        if ((Get-Item -LiteralPath $file).VersionInfo.ProductVersion.Trim() -cne $version) { throw "Wrong version of $file." }
        $built = Join-Path $root "target\release\$(Split-Path -Leaf $file)"
        if ((Get-FileHash -LiteralPath $file).Hash -ne (Get-FileHash -LiteralPath $built).Hash) { throw "Wrong build of $file." }
    }
    if ((Get-Value $entry 'DisplayName') -ne 'Tsuta Win' -or (Get-Value $entry 'DisplayVersion') -cne $version) {
        throw 'Unexpected entry in Installed apps.'
    }
    Confirm-Notepad $Folder
    if (!(Test-Shortcut $winLink $win) -or !(Test-Shortcut $trellisLink $trellis)) { throw 'Wrong Start menu targets.' }
    # The resource IDs of the eight tool icons start at 101, in this order.
    $names = 'notepad', 'registry', 'tasks', 'calculator', 'events', 'devices', 'disks', 'player'
    $tools = Join-Path $Folder 'tsuta-tools.exe'
    $commands = @(foreach ($file in Get-ChildItem -LiteralPath $toolsMenu -Filter '*.lnk' -File) {
        $link = $links.CreateShortcut($file.FullName)
        if ($link.TargetPath -ne $tools -or $file.Name -notlike 'Tsuta *') { throw 'Wrong tool shortcut.' }
        $number = 101 + [Array]::IndexOf($names, $link.Arguments)
        if (($link.IconLocation -replace ',\s*', ',') -ne "$tools,-$number") {
            throw "Unexpected shortcut icon for $($link.Arguments): $($link.IconLocation)"
        }
        $link.Arguments
    })
    if (Compare-Object $names $commands -CaseSensitive) { throw 'Unexpected tool commands.' }
    if ($Startup) {
        if ((Get-Value $run 'Tsuta Win') -cne ('"' + $win + '"') -or !(Test-Shortcut $desktop $win)) {
            throw 'Wrong startup command or desktop shortcut.'
        }
        if ($null -ne (Get-Value $run 'Tsuta Trellis')) { throw 'Trellis startup was enabled.' }
    } else {
        if ((Get-Value $run 'Tsuta Trellis') -cne ('"' + $trellis + '" --tray')) { throw 'Lost Trellis startup.' }
        if ($null -ne (Get-Value $run 'Tsuta Win') -or (Test-Path -LiteralPath $desktop)) { throw 'Inherited the old tasks.' }
        if (Test-Path -LiteralPath $fresh) { throw 'The upgrade also made a new installation.' }
    }
}

function Get-Resident([string] $File) {
    Get-CimInstance Win32_Process -Filter "Name = '$(Split-Path -Leaf $File)'" |
        Where-Object { $_.ExecutablePath -eq $File -and $_.CommandLine -notmatch '--(trellis-page-reader-v1|tsuta-looks|watch-taskbar)\b' }
}

function Confirm-Tabs {
    $saved = Get-Content -Raw -LiteralPath $settings | ConvertFrom-Json
    if (!$saved.show_hidden -or $saved.look -ne 'dark' -or $saved.tabs.upper.folder -notcontains $tab) {
        throw 'The settings or the open tab did not survive.'
    }
}

function Confirm-Removal([string] $Folder, [switch] $HoldReader) {
    # Leave both associations in place for the uninstaller to restore.
    $trellis = Join-Path $Folder 'tsuta-trellis.exe'
    Invoke-Checked $trellis '--take-folders'
    Invoke-Checked $trellis '--take-win-e'
    if ((Get-Value 'Software\Classes\Directory\shell') -ne 'Tsuta.Trellis' -or
        (Get-Value 'Software\Classes\Drive\shell') -ne 'Tsuta.Trellis' -or
        (Get-Value $shortcut) -cne ('"' + $trellis + '" --new-window')) { throw 'Folder setup failed.' }
    $uninstaller = Join-Path $Folder 'unins000.exe'
    if ($HoldReader) {
        $win = Join-Path $Folder 'tsuta-win.exe'
        $reader = Start-Reader $win
        try {
            $removal = Start-Process -FilePath $uninstaller -ArgumentList $quiet -PassThru
            Wait-Until 'both programs closed while the reader still runs' { !(Get-Resident $trellis) -and !(Get-Resident $win) }
            Start-Sleep -Milliseconds 400
            if ($reader.HasExited -or $removal.HasExited -or (Get-Value 'Software\Classes\Directory\shell') -ne 'Tsuta.Trellis') {
                throw 'Removal did not wait for the reader before restoring the associations.'
            }
        } finally { Stop-Reader $reader }
        Wait-Checked $removal
    } else {
        Invoke-Checked $uninstaller $quiet
    }
    Wait-Until 'both programs, folders and shortcuts gone, associations restored and user data retained' {
        (Test-Clean) -and !(Compare-Object $before @(Get-Associations) -CaseSensitive) -and
            !(Compare-Object $textBefore @(Get-TextDefaults) -CaseSensitive) -and
            (Test-Path -LiteralPath $settings) -and (Test-Path -LiteralPath $winData)
    }
}

if (!(Test-Clean) -or (Test-Path -LiteralPath $winData) -or (Test-Path -LiteralPath $trellisData)) {
    throw 'Found an existing installation or profile.'
}
$before = @(Get-Associations)
$textBefore = @(Get-TextDefaults)
$portable = Join-Path $root 'target\release\tsuta-win.exe'
Invoke-Checked $portable '--refresh-components'
Invoke-Checked $portable '--offer-notepad' 1
if (!(Test-Clean)) { throw 'A portable copy registered Notepad without Setup.' }
$previous = Join-Path $env:RUNNER_TEMP 'Tsuta-Trellis-Setup.exe'
$base = 'https://github.com/Phytoritas/tsuta-win/releases/download/v0.1.1'
Invoke-WebRequest "$base/Tsuta-Trellis-Setup.exe" -OutFile $previous
if ((Get-FileHash -LiteralPath $previous -Algorithm SHA256).Hash -ne '9be04173cab34df6feb5d6f396f68cd1f6539a7a624357f59a2e280dd3a28fab') {
    throw 'Expected the published Tsuta Trellis 0.1.1 installer.'
}
Invoke-Checked $previous ($quiet + '/TASKS=startup')
$trellis = Join-Path $old 'tsuta-trellis.exe'
$win = Join-Path $old 'tsuta-win.exe'
if ((Get-Value $entry 'DisplayVersion') -ne '0.1.1') { throw 'The previous version was not installed.' }
[void] [IO.Directory]::CreateDirectory($trellisData)
Set-Content -LiteralPath $settings -Value '{"look":"dark","language":"en","show_hidden":true}' -Encoding utf8NoBOM
$tab = [IO.Directory]::CreateDirectory((Join-Path $env:RUNNER_TEMP 'One tab')).FullName
$first = Start-Process -FilePath $trellis -ArgumentList '--tray' -PassThru
Wait-Until 'Trellis 0.1.1 in App Paths' { (Get-Value $trellisPaths) -eq $trellis }
Invoke-Checked $trellis $tab
Wait-Until 'the open tab in 0.1.1' { $first.Refresh(); $first.MainWindowTitle -ceq 'One tab - Tsuta Trellis' }

Update-WithReaders $trellis
Wait-Until 'only Trellis restarted' { $first.HasExited -and (Get-Resident $trellis) -and !(Get-Resident $win) }
Invoke-Checked $trellis '--quit'
Confirm-Tabs

$second = Start-Process -FilePath $trellis -ArgumentList '--tray', '--last-tabs' -PassThru
$bar = Start-Process -FilePath $win -ArgumentList $trial -PassThru
Wait-Until 'both programs running' { (Get-Resident $trellis) -and (Get-Resident $win) }
Invoke-Checked $trellis $tab
Invoke-Checked $win $trial 2
Update-WithReaders @($trellis, $win)
Wait-Until 'a running pair replaced, with the bar still in trial mode' {
    $second.HasExited -and $bar.HasExited -and (Get-Resident $trellis) -and (Get-Resident $win).CommandLine -match '--trial\b'
}
Invoke-Checked $win $trial 2
Invoke-Checked $trellis '--quit'
Confirm-Tabs
Confirm-Removal $old

Invoke-Checked $setup ($quiet + '/TASKS=startup,desktopicon')
Confirm-Install $fresh $true
Invoke-Checked $portable '--offer-notepad' 1
Invoke-Checked $portable '--refresh-components'
Confirm-Notepad $fresh
# Simulate an interrupted registration of one of our own capabilities.
Remove-ItemProperty -LiteralPath "HKCU:\$capabilities\FileAssociations" -Name '.md'
Invoke-Checked $setup ($quiet + '/TASKS=startup,desktopicon')
Confirm-Install $fresh $true
$win = Join-Path $fresh 'tsuta-win.exe'
$trellis = Join-Path $fresh 'tsuta-trellis.exe'
if ((Get-Resident $win) -or (Get-Resident $trellis)) { throw 'Silent setup started a program.' }
Start-Process -FilePath $trellis -ArgumentList '--tray'
Start-Process -FilePath $win
Wait-Until 'both programs registered by a normal start' {
    (Get-Value $winPaths) -eq $win -and (Get-Value $trellisPaths) -eq $trellis
}
Invoke-Checked $win $trial 2
Invoke-Checked $trellis $tab
Confirm-Removal $fresh -HoldReader
Write-Output 'Both upgrade paths and the new installation passed.'
