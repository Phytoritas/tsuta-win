# Disposable Windows x64 runner only. Pass the tsuta-tools test executable built
# with --release --no-run. No interaction with the regular desktop is needed.
param(
    [Parameter(Mandatory)][string]$Tests,
    [string]$Tools
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_OS -ne 'Windows' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Run this on a disposable Windows Actions runner.'
}
$Tests = (Resolve-Path -LiteralPath $Tests).Path
$available = @(& $Tests --list --format terse)
foreach ($name in 'actions_on_a_private_child','sampling_at_500') {
    if ("tasks::hosted::${name}: test" -notin $available) {throw "Missing test $name"}
}
if ('tasks::fixture::pages: test' -notin $available) {throw 'Missing preview test'}
if ('tasks::system::tests::inventories: test' -notin $available) {throw 'Missing inventory test'}
& $Tests --ignored --exact tasks::fixture::pages tasks::system::tests::inventories --test-threads=1 --nocapture
if ($LASTEXITCODE) {throw 'Task pages or inventory checks failed.'}
$work = Join-Path $env:RUNNER_TEMP ([Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$fixture = Join-Path $work 'TsutaTaskFixture.exe'
$source = Join-Path $work 'fixture.rs'
@'
#![windows_subsystem = "windows"]
fn main() {
    std::thread::sleep(std::time::Duration::from_secs(180));
}
'@ | Set-Content -LiteralPath $source -Encoding utf8
& rustc --edition 2024 -O $source -o $fixture
if ($LASTEXITCODE) {throw 'Could not build task fixture.'}
$env:TSUTA_HOSTED_TASK_FIXTURE = $fixture
try {
    if ([Diagnostics.Process]::GetCurrentProcess().SessionId -eq 0) {
        Write-Warning 'Skipped child actions. Session 0 is protected. Use a signed-in disposable runner to test these actions.'
    } else {
        & $Tests --ignored --exact tasks::hosted::actions_on_a_private_child --nocapture
        if ($LASTEXITCODE) {throw 'Task actions failed.'}
    }
    & $Tests --ignored --exact tasks::hosted::sampling_at_500 --nocapture
    if ($LASTEXITCODE) {throw 'Task sampling failed.'}
    if ($Tools) {
        # MainWindowHandle ignores hidden windows. Match only the TsutaTools
        # frame owned by our child rather than showing it to find its HWND.
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class TaskFrame {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string type, string title);
    [DllImport("user32.dll")]
    static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int owner);
    [DllImport("user32.dll")]
    static extern IntPtr SendMessageTimeoutW(IntPtr hwnd, uint message, IntPtr w, IntPtr l, uint flags, uint milliseconds, out IntPtr result);
    [DllImport("user32.dll")]
    static extern bool PostMessageW(IntPtr hwnd, uint message, IntPtr w, IntPtr l);
    public static IntPtr Find(int pid) {
        IntPtr frame = IntPtr.Zero;
        while ((frame = FindWindowEx(IntPtr.Zero, frame, "TsutaTools", null)) != IntPtr.Zero) {
            GetWindowThreadProcessId(frame, out int owner);
            if (pid == owner) return frame;
        }
        return IntPtr.Zero;
    }
    public static bool Responds(int pid) {
        IntPtr frame = Find(pid);
        return frame != IntPtr.Zero && SendMessageTimeoutW(frame, 0, IntPtr.Zero, IntPtr.Zero, 2, 2000, out _) != IntPtr.Zero;
    }
    public static bool Close(int pid) {
        IntPtr frame = Find(pid);
        return frame != IntPtr.Zero && PostMessageW(frame, 0x10, IntPtr.Zero, IntPtr.Zero);
    }
}
'@
        foreach ($arg in '/7','/performance','/users','/startup','/details','/services') {
            $window = Start-Process -FilePath $Tools -ArgumentList @('tasks',$arg) -PassThru -WindowStyle Hidden
            try {
                $until = [DateTime]::UtcNow.AddSeconds(10)
                do {
                    Start-Sleep -Milliseconds 80
                    $window.Refresh()
                } while (!$window.HasExited -and [TaskFrame]::Find($window.Id) -eq [IntPtr]::Zero -and [DateTime]::UtcNow -lt $until)
                if ($window.HasExited -or ![TaskFrame]::Responds($window.Id)) {throw "Could not open page $arg"}
                Start-Sleep -Seconds 2
                if (![TaskFrame]::Responds($window.Id) -or ![TaskFrame]::Close($window.Id) -or !$window.WaitForExit(5000)) {throw "Could not close page $arg"}
                if ($window.ExitCode) {throw "Unexpected exit on page $arg"}
                Write-Host "Task Manager $arg opened, responded and closed"
            } finally {
                if (!$window.HasExited) {$window.Kill()}
                $window.Dispose()
            }
        }
    }
} finally {
    $env:TSUTA_HOSTED_TASK_FIXTURE = $null
    foreach ($file in @($source,$fixture)) {
        if (Test-Path -LiteralPath $file) {Remove-Item -LiteralPath $file}
    }
    if (!(Get-ChildItem -LiteralPath $work)) {Remove-Item -LiteralPath $work}
}
