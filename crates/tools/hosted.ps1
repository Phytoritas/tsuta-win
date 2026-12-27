# Run only on a disposable Windows Actions desktop. No real files or system input.
param(
    [Parameter(Mandatory)][string]$Tools,
    [Parameter(Mandatory)][string]$Tests
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'Use a disposable Windows Actions runner.'
}
function Initialize-Media {
    # ServerManager lives in Windows PowerShell on hosted Server images.
    & powershell.exe -NoProfile -NonInteractive -Command @'
$ErrorActionPreference = 'Stop'
if (Get-Command Get-WindowsFeature -ErrorAction Ignore) {
    $feature = Get-WindowsFeature -Name Server-Media-Foundation
    if ($feature) {
        Write-Host "Server-Media-Foundation: $($feature.InstallState)"
        if (!$feature.Installed) {
            $setup = Install-WindowsFeature -Name Server-Media-Foundation
            Write-Host "Media Foundation installation: $($setup.ExitCode), restart needed: $($setup.RestartNeeded)"
            if (!$setup.Success -or !(Get-WindowsFeature -Name Server-Media-Foundation).Installed) {
                throw 'The runner cannot install Server-Media-Foundation.'
            }
        }
    }
}
'@
    if ($LASTEXITCODE) { throw 'Checking Server-Media-Foundation failed.' }
    foreach ($dll in 'mfplat.dll', 'mf.dll', 'mfreadwrite.dll') {
        if (!(Test-Path -LiteralPath (Join-Path $env:windir "System32/$dll"))) {
            throw "Media Foundation is incomplete. The runner lacks $dll."
        }
    }
    Write-Host 'Media Foundation runtime files present.'
    foreach ($name in 'AudioEndpointBuilder', 'Audiosrv') {
        $service = Get-Service -Name $name
        Write-Host "$name status: $($service.Status), startup: $($service.StartType)"
        if ($service.Status -ne 'Running') {
            if ($service.StartType -eq 'Disabled') { Set-Service -Name $name -StartupType Manual }
            Start-Service -Name $name
            Write-Host "$name status now: $((Get-Service -Name $name).Status)"
        }
    }
}

# A four-second uncompressed RGB movie with no audio stream. The hosted
# runner can exercise the renderer, speed and seeking even without speakers.
function New-SilentVideo([string]$Path) {
    $video = [IO.BinaryWriter]::new([IO.File]::Create($Path))
    function Write-Tag([string]$tag) { $video.Write([Text.Encoding]::ASCII.GetBytes($tag)) }
    function Write-Words([uint32[]]$words) {
        foreach ($word in $words) { $video.Write($word) }
    }
    function Write-Chunk([string]$tag, [scriptblock]$body) {
        Write-Tag $tag
        $start = $video.BaseStream.Position
        $video.Write([int]0)
        & $body
        $end = $video.BaseStream.Position
        $video.BaseStream.Position = $start
        $video.Write([int]($end - $start - 4))
        $video.BaseStream.Position = $end
    }
    $width = 64
    $height = 48
    $fps = 10
    $frames = 4 * $fps
    $bytes = 3 * $width * $height
    $pixels = [byte[]]::new($bytes)
    try {
        Write-Chunk 'RIFF' {
            Write-Tag 'AVI '
            Write-Chunk 'LIST' {
                Write-Tag 'hdrl'
                Write-Chunk 'avih' {
                    Write-Words @((1000000/$fps), ($bytes*$fps), 0, 16, $frames, 0, 1, $bytes, $width, $height, 0, 0, 0, 0)
                }
                Write-Chunk 'LIST' {
                    Write-Tag 'strl'
                    Write-Chunk 'strh' {
                        Write-Tag 'vidsDIB '
                        Write-Words @(0, 0, 0, 1, $fps, 0, $frames, $bytes, [uint32]::MaxValue, 0, 0, ($width + ($height -shl 16)))
                    }
                    Write-Chunk 'strf' {
                        Write-Words @(40, $width, $height, (1 + (24 -shl 16)), 0, $bytes, 0, 0, 0, 0)
                    }
                }
            }
            Write-Chunk 'LIST' {
                Write-Tag 'movi'
                for ($i = 0; $i -lt $frames; $i++) {
                    [Array]::Fill[byte]($pixels, [byte]($i * 5))
                    Write-Chunk '00db' { $video.Write($pixels) }
                }
            }
            Write-Chunk 'idx1' {
                for ($i = 0; $i -lt $frames; $i++) {
                    Write-Tag '00db'
                    Write-Words @(16, (4 + $i * ($bytes + 8)), $bytes)
                }
            }
        }
    } finally {
        $video.Dispose()
    }
}
$Tools = (Resolve-Path -LiteralPath $Tools).Path
$Tests = (Resolve-Path -LiteralPath $Tests).Path
$folder = Join-Path $env:RUNNER_TEMP ([Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $folder | Out-Null
$env:TSUTA_TOOL_PREVIEWS = $folder
$testsFound = @(& $Tests --list --format terse)
foreach ($test in @(
    'notepad::tests::multi_gib_open', 'notepad::tests::preview', 'calculator::preview',
    'player::preview', 'player::engine::inspect_sources', 'player::engine::silent_playback', 'player::engine::video_playback',
    'notepad::printing::virtual_pdf'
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
New-SilentVideo (Join-Path $folder 'sample.avi')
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
        if ($Tool -eq 'player' -and $FileName) {
            $leaf = [IO.Path]::GetFileName($FileName)
            do {
                if ([ToolWindow]::Title($frame).Contains($leaf)) { break }
                Start-Sleep -Milliseconds 30
            } while ($clock.Elapsed.TotalSeconds -lt 15)
            if (![ToolWindow]::Title($frame).Contains($leaf)) { throw 'Player did not show the fixture name.' }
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
Initialize-Media
& $Tests --ignored --exact player::engine::inspect_sources --nocapture
if ($LASTEXITCODE) { throw 'The generated files did not open independently of playback.' }
Test-ToolFrame 'player' $wave
if ((Get-Command Get-Printer -ErrorAction Ignore) -and (Get-Printer -Name 'Microsoft Print to PDF' -ErrorAction Ignore)) {
    & $Tests --ignored --exact notepad::printing::virtual_pdf --nocapture
    if ($LASTEXITCODE) { throw 'Local PDF printing failed.' }
} else {
    Write-Host 'Printing not tested. The hosted image lacks Microsoft Print to PDF.'
}
& $Tests --ignored --exact player::engine::video_playback player::engine::silent_playback --test-threads=1 --nocapture
if ($LASTEXITCODE) { throw 'Playback check failed. See the source, endpoint and renderer results above.' }
Write-Host 'Frame, recovery and video playback checks passed. See PCM output results above.'
