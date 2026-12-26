#Requires -Version 7.4
<#
Build the release binaries and cargo build --release -p tsuta-trellis --example measure_speed.
Run from pwsh -NoProfile -STA. Without -Desktop this only runs the windowless example.
-ReferenceBin <older release folder> alternates the two probes over the same fixture.
To reproduce the 0.2.2 baseline from a checkout with full history, first run
  ./scripts/benchmark.ps1 -PrepareReference target/before
  cargo build --release --manifest-path target/before/Cargo.toml -p tsuta-trellis --example measure_speed
Then pass -ReferenceBin target/before/target/release to the comparison.
Keep the two target directories separate so Cargo cannot reuse the other build.
For a single long file spanning many compression workers use -Files 1 -BytesPerFile 33554432.
-Desktop adds Explorer, Windows Search and all tool pairs. Use a disposable interactive
desktop, first with the Windows shell and then with -Shell Tsuta -Suite Windows when it is
already active. Use an indexed folder for -OutFile so Windows Search can find the marker.
Pass the first report's marker to -Marker for exactly the same query on the second run.
The script never switches the shell or changes search or tool settings. Keep each JSON.
#>
[CmdletBinding(DefaultParameterSetName='Run')]
param(
    [Parameter(Mandatory,ParameterSetName='Prepare')][string]$PrepareReference,
    [Parameter(Mandatory,ParameterSetName='Run')][string]$Bin,
    [Parameter(Mandatory,ParameterSetName='Run')][string]$OutFile,
    [string]$ReferenceBin,
    [ValidateRange('Positive')][int]$Runs = 7,
    [ValidateRange('Positive')][int]$Entries = 3000000,
    [ValidateRange('Positive')][int]$Items = 25000,
    [ValidateRange('Positive')][int]$Files = 512,
    [ValidateRange('Positive')][int]$BytesPerFile = 4096,
    [switch]$Desktop,
    [ValidatePattern('^TsutaSample[0-9a-f]{12}$')][string]$Marker,
    [ValidateSet('Windows','Tsuta')][string]$Shell = 'Windows',
    [ValidateSet('All','Files','Index','Windows')][string]$Suite = 'All'
)
$ErrorActionPreference = 'Stop'
if ($PrepareReference) {
    $base = (New-Item -ItemType Directory -Path $PrepareReference).FullName
    $commit = 'b7c7cfcb5b50574e8484b79ce853ad2df48a488e' # v0.2.2
    $zip = Join-Path $base 'v0.2.2.zip'
    git -C "$PSScriptRoot/.." archive --format=zip "--output=$zip" $commit
    if ($LASTEXITCODE -ne 0) { throw 'The checkout must include v0.2.2.' }
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, $base)
    $app = Join-Path $base 'crates/app'
    Add-Content -LiteralPath "$app/Cargo.toml" -Value @'

[dev-dependencies]
tsuta-index = { path = "../index" }
'@
    # Only the new live Finder has this pipe. The reference runs only generated inputs.
    $example = Get-Content -Raw -LiteralPath "$PSScriptRoot/../crates/app/examples/measure_speed.rs"
    $start = $example.IndexOf('fn below(')
    $end = $example.IndexOf('fn main()')
    if ($start -lt 0 -or $end -lt $start) { throw 'Unexpected probe layout' }
    $absent = 'fn below(_: &str) -> Value { json!({"unavailable":"no live Finder in 0.2.2"}) }'
    $probe = $example.Substring(0, $start) + $absent + [Environment]::NewLine + $example.Substring($end)
    Set-Content -LiteralPath "$app/examples/measure_speed.rs" -Value $probe
    return
}
if ($Suite -eq 'Windows' -and !$Desktop) { throw '-Suite Windows needs -Desktop' }
$Bin = (Resolve-Path -LiteralPath $Bin).Path
$probe = Join-Path $Bin 'examples\measure_speed.exe'
if (!(Test-Path -LiteralPath $probe -PathType Leaf)) { throw 'Build the release example measure_speed first.' }
$engines = @('Trellis')
if ($ReferenceBin) {
    $reference = (Resolve-Path -LiteralPath (Join-Path $ReferenceBin 'examples\measure_speed.exe')).Path
    $engines += 'Reference'
}
$OutFile = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutFile)
$parent = Split-Path -Parent $OutFile
[void][IO.Directory]::CreateDirectory($parent)
$folder = Join-Path $parent ('tsuta-speed-' + [guid]::NewGuid().ToString('N'))
$samples = [Collections.Generic.List[object]]::new()
$report = [ordered]@{
    schema = 1
    utc = [DateTime]::UtcNow.ToString('o')
    os = [Environment]::OSVersion.Version.ToString()
    processors = [Environment]::ProcessorCount
    probeSha256 = (Get-FileHash -LiteralPath $probe).Hash
    referenceSha256 = if ($ReferenceBin) { (Get-FileHash -LiteralPath $reference).Hash }
    desktop = [bool]$Desktop
    shell = if ($Desktop) { $Shell }
    suite = $Suite
    runs = $Runs
    input = @{ indexEntries=$Entries; listEntries=$Items; files=$Files; bytesPerFile=$BytesPerFile; thumbnails=48 }
    samples = $samples
    complete = $false
}

function Add-Sample([string]$Case, [string]$Side, [int]$Run, $Data) {
    $samples.Add([ordered]@{ case=$Case; side=$Side; run=$Run; data=$Data })
}

function Get-Summary {
    foreach ($set in $samples | Group-Object -Property { $_.case }, { $_.side }) {
        $first = $set.Group[0]
        $valid = @($set.Group | Where-Object { !$_.data.unavailable })
        $row = [ordered]@{ case=$first.case; side=$first.side; samples=$set.Count; available=$valid.Count }
        if ($first.case -eq 'synthetic keys' -and $valid.Count) {
            $data = $valid[0].data
            $row.perKeyMs = @{ n=$data['keys'].Count; median=$data.medianMs; p95=$data.p95Ms }
        }
        $metrics = 'ms','firstMs','completeMs','visibleMs','nameMs','openMs','queryMs','contentMs','privateBytes','listedBytes','peakBytes',
                   'readyBytes','readyResidentBytes','indexFileBytes','peakResidentBytes','buildMs','probeCpuMs',
                   'reads','writes','otherIo','readBytes','writtenBytes','zipBytes'
        foreach ($key in $metrics) {
            $numbers = @($valid | ForEach-Object { if ($null -ne $_.data[$key]) { $_.data[$key] } } | Sort-Object)
            if (!$numbers.Count) { continue }
            $row[$key] = @{
                n = $numbers.Count
                median = $numbers[[Math]::Ceiling($numbers.Count * 0.5) - 1]
                p95 = $numbers[[Math]::Ceiling($numbers.Count * 0.95) - 1]
            }
        }
        $row
    }
}

function Invoke-Measure([string]$Name, [string[]]$Arguments, [string]$Side, [string]$Root = $folder) {
    $program = if ($Side -eq 'Reference') { $reference } else { $probe }
    $raw = & $program $Name $Root @Arguments
    if ($LASTEXITCODE -ne 0) { throw "measure_speed $Name failed ($LASTEXITCODE)" }
    $raw | ConvertFrom-Json -AsHashtable
}

# Verify every byte after timing. Do not count an async Shell acceptance as a completed transfer.
function Test-Result([string]$Name, [string]$Path) {
    $source = Join-Path $folder 'source'
    if ($Name -eq 'zip') {
        $zip = [IO.Compression.ZipFile]::OpenRead($Path)
        try {
            $seen = [Collections.Generic.HashSet[string]]::new()
            foreach ($e in $zip.Entries) {
                if ($e.Name -eq '') { continue }
                if ($e.FullName.Replace('\','/') -cne ('source/' + $e.Name) -or !$seen.Add($e.Name)) { return $false }
                $stream = $e.Open()
                $copy = [IO.MemoryStream]::new()
                try {
                    $stream.CopyTo($copy)
                    $inputBytes = [IO.File]::ReadAllBytes((Join-Path $source $e.Name))
                    if (![Linq.Enumerable]::SequenceEqual[byte]($copy.ToArray(), $inputBytes)) { return $false }
                } finally { $stream.Dispose(); $copy.Dispose() }
            }
            return $seen.Count -eq $Files
        } finally { $zip.Dispose() }
    }
    $dest = Join-Path $Path 'source'
    if ([IO.Directory]::GetFiles($dest).Count -ne $Files) { return $false }
    foreach ($file in [IO.Directory]::GetFiles($source)) {
        $to = Join-Path $dest ([IO.Path]::GetFileName($file))
        if (![Linq.Enumerable]::SequenceEqual[byte]([IO.File]::ReadAllBytes($file), [IO.File]::ReadAllBytes($to))) { return $false }
    }
    return $true
}

function Measure-Files {
    $meta = Invoke-Measure prepare @($Items, $Files, $BytesPerFile)
    $report.version = $meta.version
    $archive = Join-Path $folder 'fixture.zip'
    $order = $null
    [IO.Compression.ZipFile]::CreateFromDirectory((Join-Path $folder 'source'), $archive, 'Optimal', $true)
    for ($i = 1; $i -le $Runs; $i++) {
        foreach ($name in 'list','thumbnails','copy','zip','unzip') {
            $sides = $engines.Clone()
            $reading = $name -in 'list','thumbnails'
            if ($Desktop -and $Shell -eq 'Windows' -and !$reading -and $interactive) { $sides += 'Explorer' }
            if ($i % 2 -eq 0) { [array]::Reverse($sides) }
            foreach ($side in $sides) {
                if ($reading) {
                    $data = Invoke-Measure $name @() $side
                    $expected = if ($name -eq 'list') { $Items } else { 48 }
                    Add-Sample $name $side $i $data
                    if ($data.count -ne $expected) { throw "$name count mismatch" }
                    if ($name -eq 'list') {
                        if ($order -and $order -ne $data.order) { throw 'list order changed' }
                        $order = $data.order
                    }
                    continue
                }
                $dest = Join-Path $folder "$side-$i-$name"
                if ($name -eq 'zip') { $dest += '.zip' } else { [void][IO.Directory]::CreateDirectory($dest) }
                $operation = if ($side -eq 'Explorer') { "explorer-$name" } else { $name }
                $data = Invoke-Measure $operation @($dest) $side
                if (!$data.unavailable) {
                    try { $valid = Test-Result $name $dest } catch { $valid = $false }
                    if (!$valid) {
                        $data.unavailable = 'contents did not match'
                        $data.Remove('ms')
                    } elseif ($name -eq 'zip') {
                        $data.zipBytes = (Get-Item -LiteralPath $dest).Length
                    }
                }
                Add-Sample $name $side $i $data
                if ($data.unavailable -and $side -ne 'Explorer') { throw "$name failed verification" }
            }
        }
    }
}

function Measure-Index {
    $previous = $null
    foreach ($side in $engines) {
        $indexRoot = Join-Path $folder $side
        [void][IO.Directory]::CreateDirectory($indexRoot)
        $data = Invoke-Measure index @($Entries, $Runs) $side $indexRoot
        if ($side -eq 'Trellis') { $report.version = $data.version }
        $ordered = @($data['keys'] | ForEach-Object { $_.ms } | Sort-Object)
        $data.p95Ms = $ordered[[Math]::Ceiling($ordered.Count * 0.95) - 1]
        $data.medianMs = $ordered[[Math]::Ceiling($ordered.Count * 0.5) - 1]
        Add-Sample 'synthetic keys' $side 1 $data
        if ($data.count -ne $Entries) { throw 'incomplete index fixture' }
        $keys = $data['keys']
        if ($null -ne $previous) {
            $mismatches = [Math]::Abs($previous.Count - $keys.Count)
            for ($i=0; $i -lt [Math]::Min($previous.Count,$keys.Count); $i++) {
                if ($previous[$i].key -cne $keys[$i].key -or $previous[$i].hits -ne $keys[$i].hits) { $mismatches++ }
            }
            $report.keyOrHitCountDifferences = $mismatches
        }
        $previous = $keys
    }
}

function Initialize-Probe {
    if ('FrameProbe' -as [type]) { return }
    Add-Type -AssemblyName System.Drawing.Common
    Add-Type -AssemblyName UIAutomationClient
    $refs = @('System.Drawing.Common','System.Drawing.Primitives','System.Collections','System.Diagnostics.Process',
              'System.Threading.Thread','System.ComponentModel.Primitives','System.ComponentModel.TypeConverter')
    $refs += @(Get-ChildItem -LiteralPath $PSHOME -Filter 'System.Private.Windows.*.dll' | ForEach-Object BaseName)
    Add-Type -ReferencedAssemblies $refs -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class FrameProbe {
    delegate bool Visit(IntPtr window, IntPtr arg);
    [DllImport("user32")] static extern bool EnumWindows(Visit visit, IntPtr arg);
    [DllImport("user32")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr window, out int pid);
    [DllImport("user32", CharSet=CharSet.Unicode)]
    static extern int GetClassName(IntPtr window, StringBuilder name, int size);
    [DllImport("user32")] static extern bool GetClientRect(IntPtr window, out Bounds rect);
    [DllImport("user32")] static extern bool ClientToScreen(IntPtr window, ref Point point);
    [DllImport("user32")] static extern IntPtr GetDC(IntPtr window);
    [DllImport("user32")] static extern int ReleaseDC(IntPtr window, IntPtr dc);
    [DllImport("gdi32")] static extern bool StretchBlt(IntPtr dst, int x, int y, int width, int height,
        IntPtr src, int sx, int sy, int sw, int sh, uint op);
    [DllImport("user32")] static extern void keybd_event(byte key, byte scan, int flags, IntPtr extra);
    [DllImport("user32")] static extern bool PostMessage(IntPtr w, uint msg, IntPtr wp, IntPtr lp);
    [DllImport("user32")] static extern IntPtr OpenInputDesktop(uint flags, bool inherit, uint access);
    [DllImport("user32")] static extern bool CloseDesktop(IntPtr desktop);
    struct Bounds { public int left, top, right, bottom; }
    public static bool Interactive() {
        var handle = OpenInputDesktop(0, false, 1);
        return handle != IntPtr.Zero && CloseDesktop(handle);
    }
    public static int Owner(IntPtr window) {
        GetWindowThreadProcessId(window, out int id);
        return id;
    }
    public static void Close(IntPtr window) {
        PostMessage(window, 0x10, IntPtr.Zero, IntPtr.Zero);
        var end = Stopwatch.StartNew();
        while (IsWindowVisible(window) && end.ElapsedMilliseconds < 3000) Thread.Sleep(20);
    }
    public static void Chord(byte letter) {
        keybd_event(0x5B,0,0,IntPtr.Zero);
        keybd_event(letter,0,0,IntPtr.Zero);
        keybd_event(letter,0,2,IntPtr.Zero);
        keybd_event(0x5B,0,2,IntPtr.Zero);
    }
    public static bool Type(IntPtr window, string word) {
        foreach (char c in word)
            if (!PostMessage(window, 0x102, (IntPtr)c, (IntPtr)1)) return false;
        return true;
    }
    public static HashSet<IntPtr> Visible() {
        var seen = new HashSet<IntPtr>();
        EnumWindows((w,a) => { if(IsWindowVisible(w)) seen.Add(w); return true; },IntPtr.Zero);
        return seen;
    }
    public static IntPtr Wait(HashSet<IntPtr> before, string[] owners, string kind, int timeout) {
        var watch = Stopwatch.StartNew();
        var name = new StringBuilder(128);
        do {
            IntPtr found = IntPtr.Zero;
            EnumWindows((w,a) => {
                if(before.Contains(w) || !IsWindowVisible(w) ||
                   !GetClientRect(w, out Bounds rect) || rect.right < 180 || rect.bottom < 90) return true;
                GetClassName(w,name,name.Capacity);
                if(kind.Length > 0 && name.ToString() != kind) return true;
                try {
                    using var process = Process.GetProcessById(Owner(w));
                    foreach (string owner in owners) {
                        if(string.Equals(process.ProcessName, owner, StringComparison.OrdinalIgnoreCase)) {
                            found = w;
                            return false;
                        }
                    }
                } catch (ArgumentException) {}
                return true;
            },IntPtr.Zero);
            if(found != IntPtr.Zero) return found;
            Thread.Sleep(1);
        } while (watch.ElapsedMilliseconds < timeout);
        return IntPtr.Zero;
    }

    // First content frame stable for 120 ms. Ignore the blinking caret. Keep no pixels.
    public static double Content(IntPtr window, Stopwatch watch) {
        int[] previous = null;
        double since = 0;
        var start = watch.ElapsedMilliseconds;
        const int width=320, height=180;
        using var sample = new Bitmap(width,height);
        using var graphics = Graphics.FromImage(sample);
        while (watch.ElapsedMilliseconds - start < 4000 && IsWindowVisible(window)) {
            Point point = default;
            if(!GetClientRect(window, out Bounds rect) || !ClientToScreen(window, ref point)) return -1;
            if(rect.right <= 12 || rect.bottom <= 30) return -1;
            var dst = graphics.GetHdc();
            var src = GetDC(IntPtr.Zero);
            try {
                if (src == IntPtr.Zero || !StretchBlt(dst,0,0,width,height,src,point.X+6,point.Y+24,
                        rect.right-12,rect.bottom-30,0x00CC0020)) return -1;
            } finally {
                if (src != IntPtr.Zero) ReleaseDC(IntPtr.Zero,src);
                graphics.ReleaseHdc(dst);
            }
            double time = watch.Elapsed.TotalMilliseconds;
            var pixels = new int[width*height/4 + width + height];
            int n=0, delta=0, contrast=0, last=0;
            for (int y=0;y<height;y+=2) {
                for (int x=0;x<width;x+=2) {
                    var pixel = sample.GetPixel(x,y);
                    int value = (pixel.R + 2*pixel.G + pixel.B)/4;
                    if (previous != null && n < previous.Length && Math.Abs(value-previous[n]) > 18) delta++;
                    if (x>0 && Math.Abs(value-last)>34) contrast++;
                    pixels[n++] = value;
                    last = value;
                }
            }
            if (contrast < 25) { previous = null; }
            else if (previous == null || previous.Length != pixels.Length || delta > n/100) {
                previous = pixels;
                since = time;
            } else if (time - since >= 120) return since;
            Thread.Sleep(3);
        }
        return -1;
    }
}
'@
}

function Wait-Name([IntPtr]$Handle, [string]$Name, [int]$Timeout) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $type = [System.Windows.Automation.AutomationElement]::ControlTypeProperty
    $list = [System.Windows.Automation.PropertyCondition]::new($type,[System.Windows.Automation.ControlType]::ListItem)
    $item = [System.Windows.Automation.PropertyCondition]::new($type,[System.Windows.Automation.ControlType]::DataItem)
    $condition = [System.Windows.Automation.OrCondition]::new($list, $item)
    $visible = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::IsOffscreenProperty,$false)
    $condition = [System.Windows.Automation.AndCondition]::new($condition,$visible)
    if ($Name) {
        $named = [System.Windows.Automation.PropertyCondition]::new([System.Windows.Automation.AutomationElement]::NameProperty,$Name)
        $condition = [System.Windows.Automation.AndCondition]::new($condition,$named)
    }
    do {
        try {
            $window = [System.Windows.Automation.AutomationElement]::FromHandle($Handle)
            $row = $window.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
            if ($row -and $row.Current.Name -and !$row.Current.IsOffscreen) { return $true }
        } catch [System.Windows.Automation.ElementNotAvailableException] { }
        Start-Sleep -Milliseconds 5
    } while ($clock.ElapsedMilliseconds -lt $Timeout)
    return $false
}

function Measure-Window([string]$Program,[string[]]$Arguments,[string[]]$Owners,[string]$Class,[string]$Expected,[string]$DataFolder) {
    if ($Program -and !(Test-Path -LiteralPath $Program -PathType Leaf)) { return @{ unavailable='not installed' } }
    $before = [FrameProbe]::Visible()
    $handle = [IntPtr]::Zero
    $launch = $owner = $null
    $result = [ordered]@{}
    try {
        if ($Program) {
            $start = [Diagnostics.ProcessStartInfo]::new($Program)
            $start.UseShellExecute = $false
            if ($DataFolder) { $start.Environment['LOCALAPPDATA'] = [IO.Directory]::CreateDirectory($DataFolder).FullName }
            foreach ($arg in $Arguments) { $start.ArgumentList.Add($arg) }
            $watch = [Diagnostics.Stopwatch]::StartNew()
            $launch = [Diagnostics.Process]::Start($start)
        } else {
            $watch = [Diagnostics.Stopwatch]::StartNew()
            [FrameProbe]::Chord(0x45)
        }
        $handle = [FrameProbe]::Wait($before,$Owners,$Class,8000)
        if ($handle -eq [IntPtr]::Zero) { return @{ unavailable='no new visible window' } }
        $result.visibleMs = $watch.Elapsed.TotalMilliseconds
        $owner = [Diagnostics.Process]::GetProcessById([FrameProbe]::Owner($handle))
        if ($Expected -or !$Program) {
            if (!(Wait-Name $handle $Expected 15000)) {
                $result.unavailable = 'no visible named item'
                return $result
            }
            $result.nameMs = $watch.Elapsed.TotalMilliseconds
        } else {
            $content = [FrameProbe]::Content($handle,$watch)
            if ($content -lt 0) { $result.unavailable = 'no stable nonblank content' } else { $result.contentMs = $content }
        }
        $owner.Refresh()
        $result.privateBytes = $owner.PrivateMemorySize64
        return $result
    } catch {
        $result.unavailable = 'launch or observation failed'
        $result.hresult = $_.Exception.HResult
        return $result
    } finally {
        if ($handle -ne [IntPtr]::Zero) { [FrameProbe]::Close($handle) }
        if ($owner) { $owner.Dispose() }
        if ($launch) { $launch.Dispose() }
    }
}

function Measure-Tools {
    $sys = [Environment]::SystemDirectory
    $tools = [ordered]@{
        notepad = @("$sys\notepad.exe", @(), @('notepad'))
        registry = @("$env:SystemRoot\regedit.exe", @(), @('regedit'))
        tasks = @("$sys\Taskmgr.exe", @(), @('Taskmgr'))
        calculator = @("$sys\calc.exe", @(), @('CalculatorApp','calc','Calculator'))
        events = @("$sys\mmc.exe", @("$sys\eventvwr.msc"), @('mmc'))
        devices = @("$sys\mmc.exe", @("$sys\devmgmt.msc"), @('mmc'))
        disks = @("$sys\mmc.exe", @("$sys\diskmgmt.msc"), @('mmc'))
        player = @("$env:ProgramFiles\Windows Media Player\wmplayer.exe", @(), @('wmplayer'))
    }
    foreach ($name in $tools.Keys) {
        $tool = $tools[$name]
        for ($i=1; $i -le $Runs; $i++) {
            $sides = @('Windows','Tsuta')
            if ($i % 2 -eq 0) { [array]::Reverse($sides) }
            foreach ($side in $sides) {
                # Open a blank document on every run, never the tabs saved by another trial.
                $local = if ($name -eq 'notepad') { Join-Path $folder "notepad-$side-$i" }
                $data = if ($side -eq 'Tsuta') {
                    Measure-Window "$Bin\tsuta-tools.exe" @($name) @('tsuta-tools') 'TsutaTools' -DataFolder $local
                } else {
                    Measure-Window $tool[0] $tool[1] $tool[2] '' -DataFolder $local
                }
                Add-Sample $name $side $i $data
            }
        }
    }
}

function Measure-Idle {
    $names = if ($Shell -eq 'Windows') { @('explorer','SearchHost','SearchIndexer') } else { @('tsuta-win','tsuta-trellis') }
    $initial = @{}
    $watch = [Diagnostics.Stopwatch]::StartNew()
    foreach ($name in $names) {
        foreach ($process in Get-Process -Name $name -ErrorAction SilentlyContinue) {
            $initial[$process.Id] = $process.TotalProcessorTime.TotalMilliseconds
        }
    }
    Start-Sleep -Seconds 10
    $duration = $watch.Elapsed.TotalMilliseconds
    $bytes = 0L
    $cpu = 0.0
    $counts = @{}
    $valid = $initial.Count -gt 0
    foreach ($name in $names) {
        $counts[$name] = 0
        foreach ($process in Get-Process -Name $name -ErrorAction SilentlyContinue) {
            if (!$initial.ContainsKey($process.Id)) { $valid = $false; continue }
            $cpu += $process.TotalProcessorTime.TotalMilliseconds - $initial[$process.Id]
            $initial.Remove($process.Id)
            $bytes += $process.PrivateMemorySize64
            $counts[$name]++
        }
    }
    $data = @{ intervalMs=$duration; processes=$counts }
    if ($valid -and $initial.Count -eq 0 -and $counts[$names[0]] -gt 0) {
        $data.privateBytes = $bytes
        $data.cpuMs = $cpu
        $data.cpuPercent = 100 * $cpu / $duration / [Environment]::ProcessorCount
    } else { $data.unavailable = 'process set absent or changed' }
    Add-Sample 'idle' $Shell 1 $data
}

function Measure-SearchWindow([string]$Word) {
    # Tsuta Win publishes the visible search rows after painting, with a path after the name.
    $before = [FrameProbe]::Visible()
    $handle = [IntPtr]::Zero
    $clock = [Diagnostics.Stopwatch]::StartNew()
    try {
        [FrameProbe]::Chord(0x53)
        $handle = [FrameProbe]::Wait($before,@('tsuta-win'),'TsutaWin',8000)
        if ($handle -eq [IntPtr]::Zero) { return @{ unavailable='no new search window' } }
        $type = [System.Windows.Automation.AutomationElement]::ControlTypeProperty
        $scope = [System.Windows.Automation.TreeScope]::Descendants
        $field = [System.Windows.Automation.PropertyCondition]::new($type,[System.Windows.Automation.ControlType]::Edit)
        $list = [System.Windows.Automation.PropertyCondition]::new($type,[System.Windows.Automation.ControlType]::ListItem)
        # A visible frame can precede the first accessibility tree.
        $edit = $null
        do {
            try {
                $window = [System.Windows.Automation.AutomationElement]::FromHandle($handle)
                $edit = $window.FindFirst($scope,$field)
                if ($edit) { break }
            } catch [System.Windows.Automation.ElementNotAvailableException] { }
            Start-Sleep -Milliseconds 1
        } while ($clock.ElapsedMilliseconds -lt 15000)
        if (!$edit) { return @{ unavailable='no search field' } }
        $opened = $clock.Elapsed.TotalMilliseconds
        # nameMs, like Explorer's, includes opening the window. Also retain query time alone.
        if (![FrameProbe]::Type($handle,$Word)) { return @{ unavailable='search field unavailable' } }
        do {
            foreach ($row in $window.FindAll($scope,$list)) {
                $name = $row.Current.Name
                if (!$row.Current.IsOffscreen -and ($name -eq $Word -or $name.StartsWith("$Word ", [StringComparison]::OrdinalIgnoreCase))) {
                    $shown = $clock.Elapsed.TotalMilliseconds
                    return @{ openMs=$opened; nameMs=$shown; queryMs=$shown-$opened }
                }
            }
            Start-Sleep -Milliseconds 1
        } while ($clock.ElapsedMilliseconds -lt 15000)
        return @{ unavailable='no visible search result'; openMs=$opened }
    } catch {
        return @{ unavailable='search observation failed'; hresult=$_.Exception.HResult }
    } finally {
        if ($handle -ne [IntPtr]::Zero) { [FrameProbe]::Close($handle) }
    }
}

function Measure-Search([string]$Word) {
    # Only the generated marker can satisfy a sample. Windows Server may not include this service.
    $connection = $null
    if ($Shell -eq 'Windows') {
        try {
            $connection = New-Object -ComObject ADODB.Connection
            $connection.Open("Provider=Search.CollatorDSO;Extended Properties='Application=Windows';")
            $connection.CommandTimeout = 10
        } catch { $connection = $null }
    }
    $explorer = "$env:SystemRoot\explorer.exe"
    $uri = "search-ms:query=System.FileName%3A%3D$Word&crumb=location:%3A%3A%7B20D04FE0-3AEA-1069-A2D8-08002B30309D%7D"
    for ($i=1; $i -le $Runs; $i++) {
        $sides = if ($Shell -eq 'Windows') { @('Windows Search','Explorer') } else { @('Tsuta','Tsuta window') }
        if ($i % 2 -eq 0) { [array]::Reverse($sides) }
        foreach ($side in $sides) {
            $data = switch ($side) {
                'Windows Search' {
                    if (!$connection) { @{ unavailable='provider absent' }; break }
                    try {
                        $query = "SELECT TOP 1 System.FileName FROM SYSTEMINDEX WHERE System.FileName='$Word'"
                        $clock = [Diagnostics.Stopwatch]::StartNew()
                        $rows = $connection.Execute($query)
                        $found = !$rows.EOF -and $rows.Fields.Item(0).Value -eq $Word
                        $time = $clock.Elapsed.TotalMilliseconds
                        $rows.Close()
                        if ($found) { @{ ms=$time } } else { @{ unavailable='marker not indexed' } }
                    } catch { @{ unavailable='query failed'; hresult=$_.Exception.HResult } }
                }
                'Explorer' {
                    Measure-Window $explorer @($uri) @('explorer') 'CabinetWClass' $Word
                }
                'Tsuta' { Invoke-Measure 'below' @($Word) }
                'Tsuta window' { Measure-SearchWindow $Word }
            }
            Add-Sample 'find marker' $side $i $data
        }
    }
    if ($connection) { $connection.Close() }
}

function Measure-Desktop {
    # Name without a suffix, so the two folder windows show exactly the same name.
    if (!$Marker) { $Marker = 'TsutaSample' + [Guid]::NewGuid().ToString('N').Substring(0,12) }
    $report.marker = $Marker
    $place = Join-Path $folder 'folder'
    [void][IO.Directory]::CreateDirectory($place)
    [IO.File]::WriteAllText((Join-Path $place $marker), 'sample')
    Measure-Idle
    for ($i=1; $i -le $Runs; $i++) {
        # Start Explorer only under its own shell. It can otherwise re-create the Windows desktop.
        $sides = if ($Shell -eq 'Windows') { @('Explorer','Trellis') } else { ,@('Trellis') }
        if ($i % 2 -eq 0) { [array]::Reverse($sides) }
        foreach ($side in $sides) {
            $value = if ($side -eq 'Explorer') {
                Measure-Window "$env:SystemRoot\explorer.exe" @($place) @('explorer') 'CabinetWClass' $marker
            } else {
                Measure-Window "$Bin\tsuta-trellis.exe" @($place) @('tsuta-trellis') 'TsutaTrellisWindow' $marker
            }
            Add-Sample 'same folder' $side $i $value
        }
        $value = if ($Shell -eq 'Windows') {
            Measure-Window '' @() @('explorer') 'CabinetWClass'
        } else {
            Measure-Window '' @() @('tsuta-trellis') 'TsutaTrellisWindow'
        }
        Add-Sample 'Win+E' $Shell $i $value
    }
    Measure-Search $marker
    if ($Shell -eq 'Windows') { Measure-Tools }
}

# Reserve a new report. Even a failed validation leaves its preceding raw samples.
$stream = [IO.File]::Open($OutFile, 'CreateNew', 'Write', 'Read')
try {
    $testRoot = (New-Item -ItemType Directory -Path $folder).FullName
    if ($Desktop) {
        Initialize-Probe
        $interactive = [FrameProbe]::Interactive()
        if (!$interactive) { Add-Sample 'desktop' $Shell 0 @{ unavailable='no interactive desktop' } }
    }
    if ($Suite -in 'All','Files') { Measure-Files }
    if ($Suite -in 'All','Index') { Measure-Index }
    if ($Desktop -and $interactive -and $Suite -in 'All','Windows') { Measure-Desktop }
    $report.summary = @(Get-Summary)
    $report.complete = $true
} finally {
    try {
        $bytes = [Text.Encoding]::UTF8.GetBytes(($report | ConvertTo-Json -Depth 12))
        $stream.Write($bytes)
    } finally { $stream.Dispose() }
    if ($testRoot -and $testRoot -eq $folder -and (Split-Path -Parent $testRoot) -eq $parent) {
        Remove-Item -LiteralPath $testRoot -Recurse
    }
}
