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
$pipe = "\\.\pipe\Tsuta.Win.FileTables.1.$sid"
$policy = 'SOFTWARE\Policies\Microsoft\Windows\Windows Search'
$service = 'SYSTEM\CurrentControlSet\Services\WSearch'
$classes = 'SOFTWARE\Classes\Tsuta.Win.notepad\shell\open\command'
$registered = 'SOFTWARE\RegisteredApplications'
$default = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.txt\UserChoice'
$ifeo = 'SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options'
$logon = 'SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'

# No request is sent. Only the authenticated Rust client may ask for table data.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
public static class TsutaReaderProbe {
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true, ExactSpelling=true)]
    static extern bool WaitNamedPipeW(string name, uint wait);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true, ExactSpelling=true)]
    static extern SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr security,
                                              uint create, uint flags, IntPtr template);
    public static int Listen(string name) {
        return WaitNamedPipeW(name, 500) ? 0 : Marshal.GetLastWin32Error();
    }
    public static int Connect(string name) {
        // Match crates/index/src/pipe.rs, including identification-only impersonation.
        using (var file = CreateFileW(name, 0x120083, 0, IntPtr.Zero, 3, 0x110000, IntPtr.Zero))
            return file.IsInvalid ? Marshal.GetLastWin32Error() : 0;
    }
}
'@

function Invoke-Checked([string] $File, [string[]] $Arguments, [switch] $ExpectFailure) {
    $start = [Diagnostics.ProcessStartInfo]::new($File)
    $start.UseShellExecute = $false
    foreach ($arg in $Arguments) { $start.ArgumentList.Add($arg) }
    $start.Environment['TSUTA_COMPONENT_LOG'] = '1'
    $name = Split-Path -Leaf $File
    $log = $null
    if ($File -in $setup, $package, $uninstall) {
        $log = Join-Path $env:RUNNER_TEMP ("$name-" + [guid]::NewGuid() + '.log')
        $start.ArgumentList.Add("/LOG=$log")
    }
    $beforeLogs = @(Get-ChildItem -LiteralPath $env:TEMP -File -Filter 'Setup Log *.txt' | ForEach-Object FullName)
    Write-Host "Running $name $Arguments"
    $job = [Diagnostics.Process]::Start($start)
    try {
        if (!$job.WaitForExit(120000)) { throw "Timed out running $name" }
        Write-Host "$name returned $($job.ExitCode)"
        if (($job.ExitCode -eq 0) -eq [bool]$ExpectFailure) { throw "$name returned $($job.ExitCode)" }
        if ($File -eq $uninstall) { Wait-Removal }
    } catch {
        # A nested component setup uses its own Inno-generated name in TEMP.
        if ($log -and (Test-Path -LiteralPath $log)) { Get-Content -LiteralPath $log -Tail 120 | Out-Host }
        foreach ($fileLog in Get-ChildItem -LiteralPath $env:TEMP -File -Filter 'Setup Log *.txt') {
            if ($fileLog.FullName -notin $beforeLogs -and
                (Select-String -LiteralPath $fileLog.FullName -SimpleMatch 'tsuta-components.exe' -Quiet)) {
                Get-Content -LiteralPath $fileLog.FullName -Tail 100 | Out-Host
            }
        }
        throw
    } finally { $job.Dispose() }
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
    Get-ScheduledTask -TaskPath '\' -TaskName $task -ErrorAction Ignore
}

function Get-ReaderProcess {
    Get-CimInstance Win32_Process -Filter "Name = 'tsuta-win.exe'" |
        Where-Object { $_.ExecutablePath -like "$protected\*\tsuta-win.exe" -and $_.CommandLine -like "*--read-tables $sid" } |
        Select-Object ProcessId, CommandLine
}

function Show-Reader([string] $Stage) {
    $details = [ordered]@{ stage = $Stage; task = 'absent' }
    try {
        $reader = Get-Reader
        if ($reader) {
            $details.task = [string]$reader.State
            $info = Get-ScheduledTaskInfo -InputObject $reader
            $details.lastRun = $info.LastRunTime
            $details.lastResult = '0x{0:X8}' -f $info.LastTaskResult
        }
        $details.processes = @(Get-ReaderProcess)
        $details.search = Get-SearchState | ConvertFrom-Json
        $details.package = Get-Value "$record\Packages" $sid
        $details.machineRecord = $null -ne (Get-Value $record 'State')
        $details.userRecord = $null -ne (Get-Value $record 'State' -User)
    } catch { $details.error = $_.Exception.Message }
    $details.WaitNamedPipeW = [TsutaReaderProbe]::Listen($pipe)
    $details.CreateFileW = [TsutaReaderProbe]::Connect($pipe)
    if ($details.CreateFileW -eq 0) {
        # There is a single instance. Let the reader disconnect before the authenticated check.
        $details.listeningAgain = [TsutaReaderProbe]::Listen($pipe)
    }
    Write-Host ($details | ConvertTo-Json -Depth 4 -Compress)
}

function Wait-Reader {
    $until = [datetime]::UtcNow.AddSeconds(15)
    do {
        if ((Get-Reader).State -eq 'Running' -and [TsutaReaderProbe]::Listen($pipe) -eq 0) { return }
        Start-Sleep -Milliseconds 200
    } until ([datetime]::UtcNow -ge $until)
    throw 'The scheduled reader did not enter the Running state and listen on its pipe.'
}

function Show-RemainingKey([Microsoft.Win32.RegistryKey] $Key) {
    if (!$Key) { return }
    try {
        $children = $Key.GetSubKeyNames()
        $values = foreach ($name in $Key.GetValueNames()) {
            $data = $Key.GetValue($name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            if ($data -is [byte[]]) { $data = [Convert]::ToHexString($data) }
            [ordered]@{ name = $name; kind = [string]$Key.GetValueKind($name); data = $data }
        }
        Write-Host ([ordered]@{ key = $Key.Name; subkeys = $children; values = @($values) } | ConvertTo-Json -Depth 5 -Compress)
        foreach ($child in $children) { Show-RemainingKey ($Key.OpenSubKey($child)) }
    } finally { $Key.Dispose() }
}

function Show-Remaining([string[]] $Paths) {
    foreach ($path in $Paths) {
        Write-Host "Remaining: $path"
        try {
            $item = Get-Item -LiteralPath $path -Force
            if ($item -is [Microsoft.Win32.RegistryKey]) {
                Show-RemainingKey $item
            } elseif ($item.PSIsContainer) {
                Get-ChildItem -LiteralPath $path -Recurse -Force | ForEach-Object { Write-Host "  $($_.FullName)" }
            }
        } catch { Write-Host "While inspecting $path : $($_.Exception.Message)" }
    }
}

function Wait-Removal {
    # Inno's second phase waits for the first to exit before deleting unins000.exe and the app folder.
    $elapsed = [Diagnostics.Stopwatch]::StartNew()
    $first = $true
    while ($true) {
        $left = @($removalPaths | Where-Object { Test-Path -LiteralPath $_ })
        if (!$left.Count) {
            Write-Host "Removal complete $($elapsed.ElapsedMilliseconds) ms after the uninstaller exited."
            return
        }
        $expired = $elapsed.Elapsed.TotalSeconds -ge 30
        if ($first -or $expired) { Show-Remaining $left }
        if ($expired) { throw "Removal left components behind: $($left -join ', ')" }
        $first = $false
        Start-Sleep -Milliseconds 100
    }
}

function Confirm-Removal {
    if ((Get-SearchState) -ne $before -or (Get-Untouched) -cne $foreign -or (Get-Reader) -or
        (Get-ReaderProcess) -or [TsutaReaderProbe]::Listen($pipe) -ne 2) { throw 'Settings or reader not restored.' }
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($classes)
    try {
        if (!$key -or $key.GetValueKind('') -ne 'ExpandString' -or (Get-Value $classes -User) -cne $previous) {
            throw 'Original value or registry type changed.'
        }
    } finally { if ($key) { $key.Dispose() } }
}

if ((Test-Path -LiteralPath $app) -or (Test-Path -LiteralPath $protected) -or (Get-Reader) -or
    (Test-Path -LiteralPath "HKLM:\$record") -or (Test-Path -LiteralPath "HKCU:\$record") -or
    (Test-Path -LiteralPath "HKCU:\$classes") -or (Get-Value $registered 'Tsuta Notepad' -User)) {
    throw 'A fresh runner is required.'
}
# Include every newly created parent, without requiring the removal of a pre-existing shared location.
$removalPaths = foreach ($path in $app, $protected, "HKLM:\$record", "HKCU:\$record") {
    while ((Split-Path -Leaf $path) -ne 'Tsuta Win') {
        $parent = Split-Path -Parent $path
        if (!$parent -or (Test-Path -LiteralPath $parent)) { break }
        $path = $parent
    }
    $path
}
$before = Get-SearchState
$foreign = Get-Untouched
$indexFailure = $null
$cleanup = $true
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
    if ((Split-Path $dir) -ine $protected -or (Split-Path -Leaf $dir) -notmatch '^[a-fA-F0-9]{64}$' -or
        $exe -ine (Join-Path $dir 'tsuta-win.exe')) { throw 'Unprotected reader path.' }
    foreach ($file in 'tsuta-win.exe', 'tsuta-tools.exe') {
        if ((Get-FileHash -LiteralPath (Join-Path $dir $file)).Hash -cne (Get-FileHash -LiteralPath (Join-Path $app $file)).Hash) {
            throw 'Installed program hash mismatch.'
        }
    }
    $line = '"' + (Join-Path $dir 'tsuta-tools.exe') + '" notepad "%1"'
    if ((Get-Value $classes -User) -cne $line) { throw 'Notepad registration is missing.' }
    Wait-Reader
    Show-Reader 'before index'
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
        } catch {
            # Keep checking the independent switches and both removal paths. Fail the run below.
            $indexFailure = $_
            Write-Host "Index failed: $($_.Exception.Message)"
            Show-Reader 'index failed'
        } finally { Pop-Location }
    }
    # Leave just file tables and Notepad. The shared service must be restored separately.
    Invoke-Checked $package ($quiet + @("/OWNER=$sid", '/PARTS=12'))
    Invoke-Checked $win @('--refresh-components')
    if ((Get-SearchState) -ne $before -or (Get-Value $classes -User) -cne $line -or
        (Get-Reader).State -ne 'Running' -or (Get-Value $registered 'Tsuta Player' -User) -or
        (Get-Value $registered 'Tsuta Registry Editor' -User)) { throw 'Switches were not independent.' }
    Invoke-Checked $package ($quiet + @("/OWNER=$sid", '/PARTS=2046'))
    Disable-ScheduledTask -TaskPath '\' -TaskName $task | Out-Null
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
    Wait-Reader
    Show-Reader 'removing a running reader'
    $cleanup = $false
    Invoke-Checked $uninstall $quiet
    Confirm-Removal

    # A damaged installation must be removable without a working task or pipe.
    $cleanup = $true
    Invoke-Checked $setup $quiet
    Invoke-Checked $package ($quiet + @("/OWNER=$sid", '/PARTS=12'))
    Invoke-Checked $win @('--refresh-components')
    Wait-Reader
    if ((Get-Reader).Actions[0].Execute -ine $exe -or (Get-Value $classes -User) -cne $line) {
        throw 'Second install did not restore the test fixture.'
    }
    Stop-ScheduledTask -TaskPath '\' -TaskName $task
    Disable-ScheduledTask -TaskPath '\' -TaskName $task | Out-Null
    $until = [datetime]::UtcNow.AddSeconds(30)
    while ((Get-Reader).State -ne 'Disabled' -or (Get-ReaderProcess) -or [TsutaReaderProbe]::Listen($pipe) -ne 2) {
        if ([datetime]::UtcNow -ge $until) { throw 'Cannot stop and disable the fixture reader.' }
        Start-Sleep -Milliseconds 100
    }
    # Windows may still hold the image. Verify the disposable copy again on every attempt.
    $expected = (Get-FileHash -LiteralPath $win).Hash
    while ($true) {
        try {
            if ((Get-FileHash -LiteralPath $exe).Hash -cne $expected) { throw 'Unexpected protected program.' }
            Remove-Item -LiteralPath $exe
            break
        } catch {
            if (($_.Exception.HResult -band 0xffff) -notin 5, 32, 33 -or [datetime]::UtcNow -ge $until) { throw }
            Start-Sleep -Milliseconds 100
        }
    }
    while (Test-Path -LiteralPath $exe) {
        if ([datetime]::UtcNow -ge $until) { throw "The fixture executable still exists: $exe" }
        Start-Sleep -Milliseconds 100
    }
    Show-Reader 'removing a disabled reader with a missing program'
    $cleanup = $false
    Invoke-Checked $uninstall $quiet
    Confirm-Removal
    Write-Output 'Checked untouched installation, search, registrations, upgrade, repair and removal with a running or damaged reader.'
} catch {
    Write-Host "Takeover check failed at line $($_.InvocationInfo.ScriptLineNumber): $($_.Exception.Message)"
    Show-Reader 'takeover failed'
    if ($cleanup -and (Test-Path -LiteralPath $uninstall)) {
        try { Invoke-Checked $uninstall $quiet }
        catch {
            Write-Host "Cleanup failed separately: $($_.Exception.Message)"
            Show-Reader 'cleanup failed'
        }
    }
    throw
}
if ($indexFailure) { throw $indexFailure }
