# Exercise the actual shell on a disposable, hosted Windows runner.
param([string] $Program = (Join-Path (Split-Path $PSScriptRoot) 'target\release\tsuta-trellis.exe'))
$ErrorActionPreference = 'Stop'

if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or !$env:RUNNER_TEMP -or $env:TRELLIS_HOME -or $env:TRELLIS_TEST_PIPE) {
    throw 'This check changes folder associations and requires a clean GitHub-hosted Windows runner.'
}
$Program = (Get-Item -LiteralPath $Program).FullName
if ((Split-Path -Leaf $Program) -ne 'tsuta-trellis.exe' -or (Get-Process -Name tsuta-trellis -ErrorAction Ignore)) {
    throw 'Expected tsuta-trellis.exe and no running Trellis.'
}

$classes = 'Software\Classes'
$shortcut = "$classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command"
$current = 'Software\Microsoft\Windows\CurrentVersion'
$record = 'Software\Tsuta Trellis'
$paths = "$current\App Paths\tsuta-trellis.exe"
$keys = @($shortcut, $record, $paths)
foreach ($kind in 'Directory', 'Drive') {
    $key = "$classes\$kind\shell"
    $keys += @($key, "$key\Tsuta.Trellis", "$key\Tsuta.Trellis\command")
}

function Get-Registration {
    foreach ($path in $keys) {
        $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($path)
        if (!$key) { "$path absent"; continue }
        try {
            "$path present"
            foreach ($name in ($key.GetValueNames() | Sort-Object)) {
                $value = $key.GetValue($name, $null, 'DoNotExpandEnvironmentNames')
                @($path, $name, $key.GetValueKind($name), $value) | ConvertTo-Json -Depth 6 -Compress
            }
        } finally { $key.Dispose() }
    }
}

function Invoke-Trellis([string] $Option) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $process = Start-Process -FilePath $Program -ArgumentList $Option -PassThru
    if (!$process.WaitForExit(10000) -or $process.ExitCode -ne 0) {
        throw "Trellis failed $Option"
    }
    $timer.Stop()
    # The first start after unpacking includes the look of the virus scanner at the program.
    if ($Option -like '--take-*' -and $timer.ElapsedMilliseconds -gt 3000) {
        throw "$Option took $($timer.ElapsedMilliseconds) ms."
    }
}

Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class TrellisFrames {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    public static extern IntPtr FindWindow(string name, string title);
    [DllImport("user32.dll")]
    public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
}
'@

function Wait-Folder([string] $Folder) {
    $title = "$(Split-Path -Leaf $Folder) - Tsuta Trellis"
    foreach ($try in 1..150) {
        $found = @(Get-Process -Name tsuta-trellis -ErrorAction Ignore | Where-Object Path -eq $Program)
        if ($found.Count -eq 1) {
            foreach ($class in 'TsutaTrellisWindow', 'TsutaTrellisExtra') {
                $frame = [TrellisFrames]::FindWindow($class, $title)
                if (!$frame -or ![TrellisFrames]::IsWindowVisible($frame)) { continue }
                [uint32] $owner = 0
                [void][TrellisFrames]::GetWindowThreadProcessId($frame, [ref] $owner)
                if ($owner -eq $found[0].Id) { return [pscustomobject]@{ Owner = $owner; Frame = $frame } }
            }
        }
        Start-Sleep -Milliseconds 100
    }
    throw "Trellis did not show $title"
}

if ((Test-Path -LiteralPath "HKCU:\$paths") -or
    ($null -ne [Microsoft.Win32.Registry]::GetValue("HKEY_CURRENT_USER\$record", 'Windows integration', $null))) {
    throw 'Found a previous Trellis registration.'
}
$before = @(Get-Registration)
$root = Join-Path $env:RUNNER_TEMP ("Trellis folders " + [guid]::NewGuid())
$first = [IO.Directory]::CreateDirectory((Join-Path $root 'Start [1], %TEMP%')).FullName
$second = [IO.Directory]::CreateDirectory((Join-Path $root 'Shell [2], 한 글')).FullName
try {
    Invoke-Trellis '--take-folders'
    Invoke-Trellis '--take-win-e'
    if (Get-Process -Name tsuta-trellis -ErrorAction Ignore) { throw 'A quiet switch started Trellis.' }
    foreach ($kind in 'Directory', 'Drive') {
        $key = "HKEY_CURRENT_USER\$classes\$kind\shell"
        if ([Microsoft.Win32.Registry]::GetValue($key, '', $null) -cne 'Tsuta.Trellis' -or
            [Microsoft.Win32.Registry]::GetValue("$key\Tsuta.Trellis", 'MultiSelectModel', $null) -cne 'Single' -or
            [Microsoft.Win32.Registry]::GetValue("$key\Tsuta.Trellis\command", '', $null) -cne ('"' + $Program + '" "%1"')) {
            throw "Unexpected default for $kind."
        }
    }
    if ([Microsoft.Win32.Registry]::GetValue("HKEY_CURRENT_USER\$shortcut", '', $null) -cne ('"' + $Program + '" --new-window') -or
        [Microsoft.Win32.Registry]::GetValue("HKEY_CURRENT_USER\$shortcut", 'DelegateExecute', 'missing') -cne '') {
        throw 'Unexpected Win+E command.'
    }
    Start-Process -FilePath $first
    $resident = Wait-Folder $first
    Invoke-Trellis '--take-folders'
    Invoke-Trellis '--take-win-e'
    $shell = New-Object -ComObject Shell.Application
    # Ask for the default verb, as a double click does.
    $shell.ShellExecute($second, '', '', '', 1)
    $next = Wait-Folder $second
    if ($next.Owner -ne $resident.Owner) { throw 'A second Trellis process took the folder.' }
    if ($resident.Frame -eq $next.Frame -or (Wait-Folder $first).Frame -ne $resident.Frame) {
        throw 'An external folder replaced the first window instead of opening a separate window.'
    }
} finally {
    try {
        if (Get-Process -Name tsuta-trellis -ErrorAction Ignore) { Invoke-Trellis '--quit' }
    } finally {
        Invoke-Trellis '--forget'
        Invoke-Trellis '--forget'
        if (Compare-Object $before @(Get-Registration) -CaseSensitive) { throw 'Registrations were not restored.' }
    }
}
Write-Output 'Both shell launches and restoration passed.'
