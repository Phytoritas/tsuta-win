# Run only on a disposable Windows Actions desktop. No real files or system input.
param(
    [Parameter(Mandatory)][string]$Tools,
    [Parameter(Mandatory)][string]$Tests
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'Use a disposable Windows Actions runner.'
}
$Tools = (Resolve-Path -LiteralPath $Tools).Path
$Tests = (Resolve-Path -LiteralPath $Tests).Path
$folder = Join-Path $env:RUNNER_TEMP ([Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $folder | Out-Null
$env:TSUTA_TOOL_PREVIEWS = $folder
$testsFound = @(& $Tests --list --format terse)
foreach ($test in @(
    'notepad::tests::multi_gib_open', 'notepad::tests::preview', 'calculator::preview',
    'player::preview', 'player::engine::silent_playback', 'notepad::printing::virtual_pdf'
)) {
    if (($test + ': test') -notin $testsFound) { throw "Missing test $test" }
}
& $Tests --ignored --exact notepad::tests::multi_gib_open --nocapture
if ($LASTEXITCODE) { throw 'Sparse file check failed.' }
& $Tests --ignored --exact notepad::tests::preview calculator::preview player::preview --test-threads=1
if ($LASTEXITCODE) { throw 'Offscreen drawing failed.' }
$wave = Join-Path $folder 'sample.wav'
$stream = [IO.BinaryWriter]::new([IO.File]::Create($wave))
try {
    $stream.Write([Text.Encoding]::ASCII.GetBytes('RIFF'))
    $stream.Write([int]64036)
    $stream.Write([Text.Encoding]::ASCII.GetBytes('WAVEfmt '))
    $stream.Write([int]16)
    $stream.Write([int16]1)
    $stream.Write([int16]1)
    $stream.Write([int]8000)
    $stream.Write([int]16000)
    $stream.Write([int16]2)
    $stream.Write([int16]16)
    $stream.Write([Text.Encoding]::ASCII.GetBytes('data'))
    $stream.Write([int]64000)
    $stream.Write([byte[]]::new(64000))
} finally {
    $stream.Dispose()
}
$env:TSUTA_MEDIA_FIXTURE = $wave
$note = Join-Path $folder '새 잎.txt'
[IO.File]::WriteAllText($note,'Moon')
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class ToolWindow {
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
    [DllImport("user32.dll")]
    static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint owner);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int length);
    [DllImport("user32.dll")]
    public static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
    public static IntPtr Find(int id) {
        var frame = IntPtr.Zero;
        while ((frame=FindWindowEx(IntPtr.Zero,frame,"TsutaTools",null))!=IntPtr.Zero) {
            GetWindowThreadProcessId(frame, out var owner);
            if (owner==id) return frame;
        }
        return frame;
    }
    public static string Title(IntPtr hwnd) {
        var name=new StringBuilder(1024);
        GetWindowText(hwnd,name,name.Capacity);
        return name.ToString();
    }
}
'@
function Test-ToolFrame {
    param([string]$Tool, [string]$FileName, [switch]$Edit, [switch]$Recover)
    $start = [Diagnostics.ProcessStartInfo]::new($Tools)
    $start.UseShellExecute = $false
    $start.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
    $start.ArgumentList.Add($Tool)
    if ($FileName) { $start.ArgumentList.Add($FileName) }
    $start.Environment['LOCALAPPDATA'] = $folder
    $child = [Diagnostics.Process]::Start($start)
    try {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        do {
            if ($child.HasExited) { throw "$Tool exited before drawing" }
            $frame = [ToolWindow]::Find($child.Id)
            if ($frame -ne [IntPtr]::Zero) { break }
            Start-Sleep -Milliseconds 20
        } while ($clock.Elapsed.TotalSeconds -lt 15)
        if ($frame -eq [IntPtr]::Zero) { throw "$Tool did not open" }
        if ($Edit) {
            # Send WM_CHAR only to the new fixture window on this runner.
            if (![ToolWindow]::PostMessageW($frame, 0x102, [int][char]'꽃', 0)) { throw 'Fixture edit failed' }
            # A hidden window need not get a paint request from the desktop.
            if (![ToolWindow]::PostMessageW($frame, 0xF, 0, 0)) { throw 'Fixture paint failed' }
        }
        if ($Recover -or $Edit) {
            do {
                if ([ToolWindow]::Title($frame).StartsWith('●')) { break }
                Start-Sleep -Milliseconds 30
            } while ($clock.Elapsed.TotalSeconds -lt 15)
            if (![ToolWindow]::Title($frame).StartsWith('●')) { throw 'The unsaved tab was not available' }
        }
        $null = [ToolWindow]::PostMessageW($frame, 0x10, 0, 0)
        if (!$child.WaitForExit(10000) -or $child.ExitCode) { throw "$Tool did not close normally" }
        Write-Host "$Tool opened and closed"
    } finally {
        if (!$child.HasExited) { $child.Kill() }
        $child.Dispose()
    }
}
Test-ToolFrame 'calculator'
Test-ToolFrame 'notepad' $note -Edit
Test-ToolFrame 'notepad' -Recover
if ([IO.File]::ReadAllText($note) -cne 'Moon') { throw 'Recovery changed the source file.' }
Test-ToolFrame 'player'
if ((Get-Command Get-Printer -ErrorAction Ignore) -and (Get-Printer -Name 'Microsoft Print to PDF' -ErrorAction Ignore)) {
    & $Tests --ignored --exact notepad::printing::virtual_pdf --nocapture
    if ($LASTEXITCODE) { throw 'Local PDF printing failed.' }
} else {
    Write-Host 'Printing not tested. The hosted image lacks Microsoft Print to PDF.'
}
& $Tests --ignored --exact player::engine::silent_playback --nocapture
if ($LASTEXITCODE) { throw 'Check Media Foundation and audio endpoint availability on the runner.' }
Write-Host 'All frame, recovery and silent playback checks passed.'
