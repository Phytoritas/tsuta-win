# On a disposable hosted Windows image, after installer/pack.ps1.
# This installs the release, changes Windows Search and registers the index reader, then removes the installation.
param([switch] $Hosted, [switch] $Index)

$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$admin = [Security.Principal.WindowsPrincipal]::new($identity)
if (!$Hosted -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or !$admin.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator) -or
    $env:TSUTA_HOME -or $env:TRELLIS_HOME -or $env:TRELLIS_TEST_PIPE) {
    throw 'This check needs an elevated disposable Windows runner and -Hosted.'
}

$root = Split-Path $PSScriptRoot
$setup = Join-Path $root 'dist\Tsuta-Win-Setup.exe'
$app = Join-Path $env:LOCALAPPDATA 'Programs\Tsuta Win'
$win = Join-Path $app 'tsuta-win.exe'
$package = Join-Path $app 'tsuta-components.exe'
$uninstall = Join-Path $app 'unins000.exe'
$quiet = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
$sid = $identity.User.Value
$record = 'SOFTWARE\Tsuta Win\Components'
$protected = Join-Path $env:ProgramFiles "Tsuta Win\Components\$sid"
$task = "Tsuta Win - File tables - $sid"
$policy = 'SOFTWARE\Policies\Microsoft\Windows\Windows Search'
$service = 'SYSTEM\CurrentControlSet\Services\WSearch'
$classes = 'SOFTWARE\Classes\Tsuta.Win.notepad\shell\open\command'
$registered = 'SOFTWARE\RegisteredApplications'
$default = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.txt\UserChoice'
$ifeo = 'SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options'
$logon = 'SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'

function Invoke-Checked([string] $File, [string[]] $Arguments, [switch] $ExpectFailure) {
    $start = [Diagnostics.ProcessStartInfo]::new($File)
    $start.UseShellExecute = $false
    foreach ($arg in $Arguments) { $start.ArgumentList.Add($arg) }
    $job = [Diagnostics.Process]::Start($start)
    if (!$job.WaitForExit(120000)) { throw "Timed out running $(Split-Path -Leaf $File)" }
    if (($job.ExitCode -eq 0) -eq [bool]$ExpectFailure) {
        throw "$(Split-Path -Leaf $File) returned $($job.ExitCode)"
    }
}

function Get-Value([string] $Path, [string] $Name = '', [switch] $User) {
    $hive = if ($User) { [Microsoft.Win32.Registry]::CurrentUser } else { [Microsoft.Win32.Registry]::LocalMachine }
    $key = $hive.OpenSubKey($Path)
    if (!$key) { return }
    try { $key.GetValue($Name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames) }
    finally { $key.Dispose() }
}

function Get-SearchState {
    [ordered]@{
        start = Get-Value $service 'Start'
        delayed = Get-Value $service 'DelayedAutoStart'
        state = (Get-Service WSearch -ErrorAction Ignore).Status
        policy = Get-Value $policy 'DisableSearch'
    } | ConvertTo-Json -Compress
}

function Get-Untouched {
    [ordered]@{
        shell = Get-Value $logon 'Shell' -User
        text = Get-Value $default 'ProgId' -User
        notepadFilter = Get-Value "$ifeo\notepad.exe" 'UseFilter'
        taskmgr = Get-Value "$ifeo\taskmgr.exe" 'Debugger'
        regedit = Get-Value "$ifeo\regedit.exe" 'Debugger'
    } | ConvertTo-Json -Compress
}

function Get-Reader {
    Get-ScheduledTask -TaskName $task -ErrorAction Ignore
}

if ((Test-Path -LiteralPath $app) -or (Test-Path -LiteralPath $protected) -or (Get-Reader) -or
    (Test-Path -LiteralPath "HKLM:\$record") -or (Test-Path -LiteralPath "HKCU:\$record") -or
    (Test-Path -LiteralPath "HKCU:\$classes") -or (Get-Value $registered 'Tsuta Notepad' -User)) {
    throw 'A fresh runner is required.'
}
$before = Get-SearchState
$foreign = Get-Untouched
try {
    Invoke-Checked $setup $quiet
    if ((Test-Path -LiteralPath $protected) -or (Get-Reader) -or (Get-SearchState) -ne $before -or
        (Get-Untouched) -cne $foreign) { throw 'The fresh installation changed Windows.' }
    Invoke-Checked $win @('--read-tables', $sid) -ExpectFailure
    Invoke-Checked $win @('--apply-components', $sid, '2046') -ExpectFailure
    if (Test-Path -LiteralPath $protected) { throw 'Unprotected program applied a switch.' }

    $previous = '%SystemRoot%\System32\notepad.exe "%1"'
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($classes)
    try { $key.SetValue('', $previous, [Microsoft.Win32.RegistryValueKind]::ExpandString) }
    finally { $key.Dispose() }
    # All machine parts. Shell is tested by test-shell.ps1 in an interactive session.
    Invoke-Checked $package ($quiet + @("/OWNER=$sid", '/PARTS=2046'))
    Invoke-Checked $win @('--refresh-components')
    if ((Get-Value $policy 'DisableSearch') -ne 1 -or (Get-Untouched) -cne $foreign) { throw 'Wrong search policy or unrelated setting changed.' }
    $search = Get-Service WSearch -ErrorAction Ignore
    if ($search -and ($search.Status -ne 'Stopped' -or $search.StartType -ne 'Disabled')) { throw 'WSearch is not off.' }
    $reader = Get-Reader
    if (!$reader -or $reader.Actions.Count -ne 1 -or $reader.Actions[0].Arguments -cne "--read-tables $sid") { throw 'Wrong reader.' }
    $exe = $reader.Actions[0].Execute
    $dir = Split-Path $exe
    if ((Split-Path $dir) -ine $protected -or (Split-Path -Leaf $dir) -notmatch '^[a-fA-F0-9]{64}$') { throw 'Unprotected reader path.' }
    foreach ($file in 'tsuta-win.exe', 'tsuta-tools.exe') {
        if ((Get-FileHash -LiteralPath (Join-Path $dir $file)).Hash -cne (Get-FileHash -LiteralPath (Join-Path $app $file)).Hash) {
            throw 'Installed program hash mismatch.'
        }
    }
    $line = '"' + (Join-Path $dir 'tsuta-tools.exe') + '" notepad "%1"'
    if ((Get-Value $classes -User) -cne $line) { throw 'Notepad registration is missing.' }
    $until = [datetime]::UtcNow.AddSeconds(15)
    do {
        $live = (Get-Reader).State -eq 'Running'
        if (!$live) { Start-Sleep -Milliseconds 200 }
    } until ($live -or [datetime]::UtcNow -ge $until)
    if (!$live) { throw 'Reader did not enter the Running state.' }
    $scheduler = New-Object -ComObject 'Schedule.Service'
    $scheduler.Connect()
    $access = $scheduler.GetFolder('\').GetTask($task).GetSecurityDescriptor(4)
    $rules = [Security.AccessControl.RawSecurityDescriptor]::new($access).DiscretionaryAcl
    $read = @($rules | Where-Object { $_.SecurityIdentifier.Value -eq $sid -and $_.AceType -eq 'AccessAllowed' })
    $modify = [Security.AccessControl.FileSystemRights]'Write, ExecuteFile, Delete, ChangePermissions, TakeOwnership'
    if (!$read.Count -or ($read | Where-Object { ($_.AccessMask -band $modify) -ne 0 })) {
        throw 'The interactive account must have read-only access to the protected task.'
    }
    if ($Index) {
        Push-Location -LiteralPath $root
        try {
            pwsh -NoProfile -File crates/index/hosted.ps1
            if ($LASTEXITCODE -ne 0) { throw 'The index check failed.' }
        } finally { Pop-Location }
    }
    # Leave just file tables and Notepad. The shared service must be restored separately.
    Invoke-Checked $package ($quiet + @("/OWNER=$sid", '/PARTS=12'))
    Invoke-Checked $win @('--refresh-components')
    if ((Get-SearchState) -ne $before -or (Get-Value $classes -User) -cne $line -or
        (Get-Reader).State -ne 'Running' -or (Get-Value $registered 'Tsuta Player' -User) -or
        (Get-Value $registered 'Tsuta Registry Editor' -User)) { throw 'Switches were not independent.' }
    Invoke-Checked $package ($quiet + @("/OWNER=$sid", '/PARTS=2046'))
    Disable-ScheduledTask -TaskName $task | Out-Null
    Invoke-Checked $setup $quiet
    if ((Get-Value $classes -User) -cne $line -or !(Get-Reader).Settings.Enabled) { throw 'Update did not restore active choices.' }
    # Missing tooling must not block repair on the next update.
    $tools = Join-Path $dir 'tsuta-tools.exe'
    Rename-Item -LiteralPath $tools -NewName 'tsuta-tools-held.exe'
    try {
        Invoke-Checked $setup $quiet
        if (!(Test-Path -LiteralPath $tools)) { throw 'Missing protected tool not repaired.' }
    } finally {
        $held = Join-Path $dir 'tsuta-tools-held.exe'
        if (Test-Path -LiteralPath $held) { Remove-Item -LiteralPath $held }
    }
    Invoke-Checked $uninstall $quiet
    if ((Get-SearchState) -ne $before -or (Get-Untouched) -cne $foreign -or (Get-Reader)) { throw 'Settings not restored.' }
    if ((Test-Path -LiteralPath $protected) -or (Test-Path -LiteralPath $app) -or
        (Test-Path -LiteralPath "HKLM:\$record") -or (Test-Path -LiteralPath "HKCU:\$record")) { throw 'Removal left components behind.' }
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($classes)
    try {
        if (!$key -or $key.GetValueKind('') -ne 'ExpandString' -or (Get-Value $classes -User) -cne $previous) {
            throw 'Original value or registry type changed.'
        }
    } finally { if ($key) { $key.Dispose() } }
    Write-Output 'Checked untouched installation, protected reader, search, registrations, upgrade, repair and removal.'
} finally {
    if (Test-Path -LiteralPath $uninstall) { Invoke-Checked $uninstall $quiet }
}
