# Called only from test-shell.ps1 on the disposable hosted Windows desktop.
if (!$Hosted -or $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_ACTIONS -ne 'true' -or
    $env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Hosted shell test required.' }
Add-Type -AssemblyName Accessibility, System.Drawing.Common
Add-Type -ReferencedAssemblies ([Accessibility.IAccessible].Assembly.Location) -CompilerOptions '/nowarn:1701' -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
using Accessibility;

public static class DesktopPixels {
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left,top,right,bottom; }
    [StructLayout(LayoutKind.Sequential)] struct Minimized { public int size,width,xgap,ygap,arrange; }
    [DllImport("user32.dll")] static extern bool SystemParametersInfoW(uint command,int size,ref Minimized data,int flags);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern bool SystemParametersInfoW(uint command,int size,StringBuilder path,int flags);
    [DllImport("user32.dll",CharSet=CharSet.Unicode,SetLastError=true)] static extern bool SystemParametersInfoW(uint command,int size,string path,int flags);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags,int x,int y,uint data,UIntPtr info);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr window);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr window, int cmd);
    [DllImport("user32.dll")] public static extern IntPtr GetTaskmanWindow();
    [DllImport("user32.dll")] public static extern int GetWindowLongW(IntPtr hwnd, int index);
    [DllImport("shell32.dll",CharSet=CharSet.Unicode,ExactSpelling=true)] public static extern void SHChangeNotify(int kind,uint flags,string first,IntPtr second);
    [DllImport("oleacc.dll")] static extern int AccessibleObjectFromWindow(IntPtr window, uint id, ref Guid iid, [MarshalAs(UnmanagedType.Interface)] out IAccessible items);
    [DllImport("oleacc.dll")] static extern int AccessibleChildren(IAccessible items, int start, int count,
        [Out,MarshalAs(UnmanagedType.LPArray,SizeParamIndex=2)] object[] children,out int got);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window,out Rect bounds);
    [DllImport("user32.dll")] static extern int GetSystemMetrics(int index);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(long point);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeoutW(IntPtr window,int msg,IntPtr w,IntPtr l,int options,int timeout,out IntPtr answer);
    [DllImport("user32.dll")] public static extern uint GetSysColor(int index);
    [DllImport("user32.dll")] public static extern bool SetSysColors(int count,int[] indices,uint[] colours);
    [DllImport("dwmapi.dll")] public static extern int DwmFlush();
    public static int Arrange() {
        var v = new Minimized { size=Marshal.SizeOf<Minimized>() };
        if (!SystemParametersInfoW(43,v.size,ref v,0)) throw new Exception("GETMINIMIZEDMETRICS failed");
        return v.arrange;
    }
    public static string Wallpaper() {
        var path = new StringBuilder(32768);
        if (!SystemParametersInfoW(115,path.Capacity,path,0)) throw new Exception("GETDESKWALLPAPER failed");
        return path.ToString();
    }
    public static void Change(string path) {
        if (!SystemParametersInfoW(20,0,path,3)) throw new Exception("SETDESKWALLPAPER failed "+Marshal.GetLastWin32Error());
    }
    public static int Count(IntPtr list) {
        IntPtr count;
        if (SendMessageTimeoutW(list,0x1004,IntPtr.Zero,IntPtr.Zero,2,2000,out count)==IntPtr.Zero)
            throw new Exception("LVM_GETITEMCOUNT failed");
        return (int)count;
    }
    public class Icon {
        public string Name;
        public int Left, Top, Width, Height;
        public override string ToString() => $"{Name} ({Left},{Top}) {Width}x{Height}";
    }
    public static Icon[] Items(IntPtr list) {
        Guid id = typeof(IAccessible).GUID;
        IAccessible items;
        Marshal.ThrowExceptionForHR(AccessibleObjectFromWindow(list, 0xfffffffc, ref id, out items));
        try {
            int n = items.accChildCount;
            if (n==0) return Array.Empty<Icon>();
            // The desktop includes a hidden child window. Its IDispatch is not
            // the next item ID, so 1..accChildCount ends with E_INVALIDARG.
            var children = new object[n];
            Marshal.ThrowExceptionForHR(AccessibleChildren(items,0,n,children,out int got));
            var icons = new Icon[n];
            int used = 0;
            for(int i=0; i<got; ++i) {
                var child = children[i] as IAccessible;
                var source = child ?? items;
                object key = child==null ? children[i] : 0;
                try {
                    if (source.get_accRole(key) is not 0x22) continue; // ROLE_SYSTEM_LISTITEM
                    var item = new Icon { Name = source.get_accName(key) };
                    source.accLocation(out item.Left,out item.Top,out item.Width,out item.Height,key);
                    icons[used++] = item;
                } finally {
                    if (child!=null && Marshal.IsComObject(child)) Marshal.ReleaseComObject(child);
                }
            }
            Array.Resize(ref icons,used);
            return icons;
        } finally { Marshal.ReleaseComObject(items); }
    }
    public static string Position(IntPtr window) {
        if(!GetWindowRect(window,out Rect rect)) return "missing";
        return $"{rect.left},{rect.top} / {rect.right},{rect.bottom}";
    }
    public static bool Outside(IntPtr window) {
        Rect area;
        if (!IsIconic(window) || !GetWindowRect(window,out area)) return false;
        var x=GetSystemMetrics(76); var y=GetSystemMetrics(77);
        return area.right<=x || area.bottom<=y || area.left>=x+GetSystemMetrics(78) || area.top>=y+GetSystemMetrics(79);
    }
    public static bool Over(IntPtr list,int x,int y) {
        return list!=IntPtr.Zero && WindowFromPoint(((long)y<<32)|(uint)x)==list;
    }
    public static void Button(bool down) { mouse_event(down ? 2u : 4u,0,0,0,UIntPtr.Zero); }
}
'@

function Get-IconList {
    $roots = @([ShellProbe]::GetShellWindow()) + @([ShellProbe]::Windows() |
        Where-Object { $_.cls -eq 'WorkerW' -and $_.pid -eq [ShellProbe]::Shell() } |
        ForEach-Object { [IntPtr]$_.hwnd })
    foreach ($root in $roots) {
        $view = [ShellProbe]::Child($root,'SHELLDLL_DefView')
        if ($view -eq [IntPtr]::Zero) { continue }
        $list = [ShellProbe]::Child($view,'SysListView32')
        if ($list -ne [IntPtr]::Zero -and [ShellProbe]::Owner($list) -eq [ShellProbe]::Shell()) { return $list }
    }
    throw 'The current shell has no desktop icon list.'
}

function Get-TestIcon([IntPtr]$List) {
    foreach ($entry in [DesktopPixels]::Items($List)) {
        if ($entry.Name -eq $fixture.name -and $entry.Width -gt 0 -and $entry.Height -gt 0) { return $entry }
    }
}

function Hide-TestTerminal {
    foreach ($app in [ShellProbe]::Windows()) {
        if (!$app.visible -or $app.iconic -or $app.process -notin 'WindowsTerminal','conhost' -or
            $app.cls -notin 'CASCADIA_HOSTING_WINDOW_CLASS','ConsoleWindowClass') { continue }
        $window = [IntPtr]$app.hwnd
        $process = Get-Process -Id $app.pid -ErrorAction Ignore
        if (!$process -or $process.SessionId -ne $session -or [ShellProbe]::Owner($window) -ne $app.pid) { continue }
        $fixture.terminals.Add($app)
        [void][DesktopPixels]::ShowWindowAsync($window,0)
        if (!(Wait-Probe { ![DesktopPixels]::IsWindowVisible($window) } 4)) { throw 'Runner terminal did not hide.' }
    }
}

function Restore-TestTerminal {
    foreach ($app in $fixture.terminals) {
        $window = [IntPtr]$app.hwnd
        if ([ShellProbe]::Owner($window) -eq $app.pid) {
            [void][DesktopPixels]::ShowWindowAsync($window,4)
        }
    }
}

function New-Pattern([string]$Name, [string[]]$Colours) {
    $bitmap = [Drawing.Bitmap]::new($fixture.width,$fixture.height)
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
        $mid = [int]($fixture.width / 2)
        for ($i = 0; $i -lt 2; $i++) {
            $brush = [Drawing.SolidBrush]::new([Drawing.ColorTranslator]::FromHtml($Colours[$i]))
            try { $graphics.FillRectangle($brush,$i*$mid,0,$fixture.width,$fixture.height) }
            finally { $brush.Dispose() }
        }
        $path = Join-Path $env:RUNNER_TEMP "$Name.bmp"
        $bitmap.Save($path,[Drawing.Imaging.ImageFormat]::Bmp)
        return $path
    } finally { $graphics.Dispose(); $bitmap.Dispose() }
}

function New-PixelFixture {
    if (!(Test-Owner 'explorer')) { throw 'The baseline desktop is not Explorer.' }
    $bounds = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $script:fixture = @{
        terminals = [Collections.Generic.List[object]]::new()
        name = 'Tsuta-pixels-' + [Guid]::NewGuid().ToString('N').Substring(0,6)
        width = $bounds.Width
        height = $bounds.Height
        wall = [DesktopPixels]::Wallpaper()
        colour = [DesktopPixels]::GetSysColor(1)
        bin = '{645FF040-5081-101B-9F08-00AA002F954E}'
        key = 'Software\Microsoft\Windows\CurrentVersion\Explorer\HideDesktopIcons\NewStartPanel'
        first = @('#3A86C9','#EAC776')
        second = @('#8646C9','#76C7AC')
    }
    $homeDir = Join-Path $env:LOCALAPPDATA 'Tsuta Win'
    [void][IO.Directory]::CreateDirectory($homeDir)
    $settingsFile = Join-Path $homeDir 'settings.json'
    if (Test-Path -LiteralPath $settingsFile) { throw 'Expected a fresh runner profile.' }
    [IO.File]::WriteAllText($settingsFile,'{"welcomed":true}')
    Hide-TestTerminal
    $fixture.folder = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) $fixture.name
    [void][IO.Directory]::CreateDirectory($fixture.folder)
    [DesktopPixels]::SHChangeNotify(8,0x1005,$fixture.folder,[IntPtr]::Zero)
    $fixture.registry = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($fixture.key)
    $fixture.oldBin = $fixture.registry.GetValue($fixture.bin)
    $fixture.registry.SetValue($fixture.bin,0,[Microsoft.Win32.RegistryValueKind]::DWord)
    $fixture.one = New-Pattern 'tsuta-wall-1' $fixture.first
    $fixture.two = New-Pattern 'tsuta-wall-2' $fixture.second
    [DesktopPixels]::Change($fixture.one)
    $fixture.form = [Windows.Forms.Form]::new()
    $fixture.form.Text = 'Tsuta minimized test'
    $fixture.form.Show()
    $fixture.form.WindowState = 'Minimized'
    if (!(Wait-Probe { [DesktopPixels]::IsIconic($fixture.form.Handle) } 4)) { throw 'Test window did not minimize.' }
    $oldList = Get-IconList
    $found = Wait-Probe { $fixture.oldIcon = Get-TestIcon $oldList; $null -ne $fixture.oldIcon } 10
    $fixture.baseline = [DesktopPixels]::Items($oldList)
    Write-Host "[Explorer] $($fixture.baseline -join ' | ')"
    Write-Host ('[Explorer] list style={0:X8}' -f [DesktopPixels]::GetWindowLongW($oldList,-16))
    if (!$found) { throw "Explorer did not show the test folder $($fixture.name)." }
    if ($fixture.baseline.Count -ne [DesktopPixels]::Count($oldList)) { throw 'Incomplete Explorer icon list.' }
}

function Restore-PixelFixture {
    if (!$fixture) { return }
    Restore-TestTerminal
    if ($fixture.form) { $fixture.form.Dispose() }
    if ($fixture.registry) {
        try {
            if ($null -eq $fixture.oldBin) { $fixture.registry.DeleteValue($fixture.bin,$false) }
            else { $fixture.registry.SetValue($fixture.bin,$fixture.oldBin,[Microsoft.Win32.RegistryValueKind]::DWord) }
        } finally { $fixture.registry.Dispose() }
    }
    [void][DesktopPixels]::SetSysColors(1,[int[]]@(1),[uint32[]]@($fixture.colour))
    [DesktopPixels]::Change($fixture.wall)
    if ($fixture.folder -and [IO.Directory]::Exists($fixture.folder) -and ![IO.Directory]::GetFileSystemEntries($fixture.folder).Length) {
        Remove-Item -LiteralPath $fixture.folder
    }
}

function Get-DesktopPicture([string]$Name) {
    Assert-ShellOwner
    if (!$script:activeProbe -or !(Test-Owner 'tsuta-win')) { throw 'Not our disposable desktop.' }
    [void][DesktopPixels]::DwmFlush()
    $capture = [Drawing.Bitmap]::new($fixture.width,$fixture.height)
    $graphics = [Drawing.Graphics]::FromImage($capture)
    try {
        $graphics.CopyFromScreen(0,0,0,0,$capture.Size)
        if ($Name) { $capture.Save((Join-Path $outDirectory "desktop-$Name.png"),[Drawing.Imaging.ImageFormat]::Png) }
        return $capture
    } catch { $capture.Dispose(); throw }
    finally { $graphics.Dispose() }
}

function Test-Pixel($Image, [int]$X, [int]$Y, [Drawing.Color]$Expected) {
    $actual = $Image.GetPixel($X,$Y)
    # Windows may transcode a BMP to JPEG before exposing the file to the shell.
    return [Math]::Abs($actual.R-$Expected.R) -le 3 -and
           [Math]::Abs($actual.G-$Expected.G) -le 3 -and [Math]::Abs($actual.B-$Expected.B) -le 3
}

function Test-PaintedIcons([IntPtr]$List,$Picture,$Left,$Right,
                           $Icons = [DesktopPixels]::Items($List), $Count = $fixture.baseline.Count) {
    if (!$icons.Count -or $icons.Count -ne [DesktopPixels]::Count($List) -or
        $icons.Count -ne $Count) { return $false }
    foreach ($icon in $icons) {
        $x = [int]($icon.Left + $icon.Width/2)
        $y = $icon.Top + 1
        if ($x -lt 0 -or $x -ge $Picture.Width -or $y -lt 0 -or $y -ge $Picture.Height -or
            ![DesktopPixels]::Over($List,$x,$y)) { return $false }
        # Check the icon itself. A label or a populated but not yet painted
        # list must not make the wallpaper screenshot look complete.
        $colours = [Collections.Generic.HashSet[int]]::new()
        for ($j=$y; $j -lt $icon.Top+$icon.Height/2; $j+=3) {
            for ($i=$x-8; $i -le $x+8; $i+=4) {
                $expected = if ($i -lt $Picture.Width/2) { $Left } else { $Right }
                if (!(Test-Pixel $Picture $i $j $expected)) {
                    [void]$colours.Add($Picture.GetPixel($i,$j).ToArgb())
                }
            }
        }
        # A solid selection highlight alone is not an icon.
        if ($colours.Count -lt 2) { return $false }
    }
    return $true
}

function Wait-IconPicture([string]$Name,[IntPtr]$List,[string[]]$Names,$MovedFrom) {
    $left = [Drawing.ColorTranslator]::FromHtml($fixture.first[0])
    $right = [Drawing.ColorTranslator]::FromHtml($fixture.first[1])
    $state = @{ picture=$null; frames=0; positions=''; samples=0 }
    $watch = [Diagnostics.Stopwatch]::StartNew()
    try {
        $ok = Wait-Probe {
            if ($state.picture) { $state.picture.Dispose() }
            $state.picture = Get-DesktopPicture
            $icons = [DesktopPixels]::Items($List)
            $state.samples++
            $positions = ($icons | Sort-Object Name) -join ' | '
            if ($positions -ne $state.positions) { $state.frames = 0 }
            $state.positions = $positions
            $present = $icons.Count -eq $Names.Count -and
                !(Compare-Object $Names $icons.Name) -and
                (Test-PaintedIcons $List $state.picture $left $right $icons $Names.Count)
            if ($present -and $MovedFrom) {
                $next = $icons | Where-Object Name -EQ $MovedFrom.Name
                $present = $next -and [Math]::Abs($next.Left-$MovedFrom.Left) -gt $MovedFrom.Width
            }
            if ($present) { $state.frames++ } else { $state.frames = 0 }
            $state.frames -ge 3
        } 5
        Write-Host "[$Name] stable=$ok samples=$($state.samples) elapsed=$($watch.ElapsedMilliseconds)ms $($state.positions)"
        $state.picture.Save((Join-Path $outDirectory "desktop-$Name.png"),[Drawing.Imaging.ImageFormat]::Png)
        if (!$ok) { throw "Desktop icons did not stay visible in $Name." }
        return $state.picture.Clone()
    } finally { if ($state.picture) { $state.picture.Dispose() } }
}

function Test-Pattern([string]$Name,[string[]]$Colours,[IntPtr]$List) {
    $left = [Drawing.ColorTranslator]::FromHtml($Colours[0])
    $right = [Drawing.ColorTranslator]::FromHtml($Colours[1])
    $ok = Wait-Probe {
        $picture = Get-DesktopPicture
        try {
            foreach ($y in 0.33,0.60,0.85) {
                foreach ($x in 0.33,0.42,0.63,0.86) {
                    $expected = if ($x -lt 0.5) { $left } else { $right }
                    if (!(Test-Pixel $picture ($x*$fixture.width) ($y*$fixture.height) $expected)) { return $false }
                }
            }
            return Test-PaintedIcons $List $picture $left $right
        } finally { $picture.Dispose() }
    } 8
    $picture = Get-DesktopPicture $Name
    try {
        foreach ($x in 0.33,0.63) {
            $actual = $picture.GetPixel([int]($x*$fixture.width),[int](0.6*$fixture.height))
            Write-Host "[$Name] x=$x RGB $($actual.R) $($actual.G) $($actual.B)"
        }
    } finally { $picture.Dispose() }
    return $ok
}

function Compare-Region($Reference,$Current,[int]$X,[int]$Y) {
    $different = 0
    for ($j = $Y-4; $j -lt $Y+94; $j++) {
        for ($i = $X-4; $i -lt $X+148; $i++) {
            if ($Reference.GetPixel($i,$j).ToArgb() -ne $Current.GetPixel($i,$j).ToArgb()) { $different++ }
        }
    }
    return $different
}

function Move-Pointer([int]$X,[int]$Y) {
    Assert-ShellOwner
    if (![DesktopPixels]::SetCursorPos($X,$Y)) { throw 'SetCursorPos failed.' }
    [Windows.Forms.Application]::DoEvents()
    Start-Sleep -Milliseconds 50
}

function Start-DesktopDrag([IntPtr]$List,[int]$X,[int]$Y,[int]$ToX,[int]$ToY, [switch]$Icon) {
    Move-Pointer $X $Y
    if (![DesktopPixels]::Over($List,$X,$Y) -or ![DesktopPixels]::Over($List,$ToX,$ToY)) {
        throw "Desktop does not cover ($X,$Y) to ($ToX,$ToY)."
    }
    [DesktopPixels]::Button($true)
    Start-Sleep -Milliseconds 60
    if ($Icon) {
        # Allow the first OLE drag to start while still on the item.
        Move-Pointer ($X+10) $Y
        Start-Sleep -Milliseconds 300
    }
    for ($i = 1; $i -le 8; $i++) {
        Move-Pointer ($X + ($ToX-$X)*$i/8) ($Y + ($ToY-$Y)*$i/8)
    }
}

function Test-Marquee([IntPtr]$List) {
    $x = [int]($fixture.width*0.63)
    $y = [int]($fixture.height*0.38)
    $before = Get-DesktopPicture 'before-selection'
    $during = $null
    $after = $null
    try {
        try {
            Start-DesktopDrag $List $x $y ($x+144) ($y+90)
            $during = Get-DesktopPicture 'during-selection'
        } finally { [DesktopPixels]::Button($false) }
        Move-Pointer ($x+170) ($y+120)
        Start-Sleep -Milliseconds 250
        $after = Get-DesktopPicture 'after-selection'
        $marked = Compare-Region $before $during $x $y
        $left = Compare-Region $before $after $x $y
        Write-Host "[selection] changed=$marked remaining=$left"
        return $marked -gt 0 -and $left -eq 0
    } finally {
        if ($after) { $after.Dispose() }
        if ($during) { $during.Dispose() }
        $before.Dispose()
    }
}

function Test-MoveIcon([IntPtr]$List) {
    $rect = Get-TestIcon $List
    if (!$rect) { throw 'Test folder missing before drag.' }
    $x = [int]($rect.Left+$rect.Width/2)
    $y = [int]($rect.Top+[Math]::Min(22.0,$rect.Height/3))
    $targetX = [int]($fixture.width * 0.75)
    $targetY = [int]($fixture.height * 0.68)
    $sample = if ($x -lt $fixture.width/2) { 0.37 } else { 0.67 }
    $before = Get-DesktopPicture 'before-move'
    $after = $null
    try {
        $background = $before.GetPixel([int]($fixture.width*$sample),$y)
        try {
            Start-DesktopDrag $List $x $y $targetX $targetY -Icon
            Start-Sleep -Milliseconds 200
            $dragging = Get-DesktopPicture 'during-move'
            $dragging.Dispose()
        }
        finally { [DesktopPixels]::Button($false) }
        $moved = Wait-Probe {
            $next = Get-TestIcon $List
            $next -and [Math]::Abs($next.Left-$rect.Left) -gt $rect.Width
        } 5
        Write-Host "[move] from=$rect to=$(Get-TestIcon $List)"
        Move-Pointer ($targetX+90) ($targetY+60)
        $after = Wait-IconPicture 'after-move' $List $fixture.baseline.Name $rect
        $marked = 0
        $left = 0
        for ($j = $y-12; $j -le $y+12; $j++) {
            for ($i = $x-12; $i -le $x+12; $i++) {
                if (!(Test-Pixel $before $i $j $background)) { $marked++ }
                if (!(Test-Pixel $after $i $j $background)) { $left++ }
            }
        }
        Write-Host "[move] moved=$moved original=$marked remaining=$left"
        return $moved -and $marked -gt 0 -and $left -eq 0
    } finally {
        if ($after) { $after.Dispose() }
        $before.Dispose()
    }
}

function Test-DesktopPixels($Data) {
    if (!$script:activeProbe -or !$fixture) { throw 'No test desktop fixture.' }
    $list = Get-IconList
    Write-Host ('[Tsuta] list style={0:X8}' -f [DesktopPixels]::GetWindowLongW($list,-16))
    Test-Feature $Data 'wallpaper' { Test-Pattern 'picture' $fixture.first $list }
    Test-Feature $Data 'visibleIcons' {
        [void](Wait-Probe { $null -ne (Get-TestIcon $list) } 6)
        $shown = [DesktopPixels]::Items($list)
        Write-Host "[Tsuta] $($shown -join ' | ')"
        if (!$fixture.baseline) { throw 'Missing Explorer icon list.' }
        if ($shown.Count -ne [DesktopPixels]::Count($list)) { throw 'Incomplete Tsuta icon list.' }
        $diff = @(Compare-Object @($fixture.baseline.Name) @($shown.Name))
        if ($diff.Count) { Write-Host ($diff | ConvertTo-Json -Compress) }
        $diff.Count -eq 0
    }
    Test-Feature $Data 'positions' {
        if (!$fixture.oldIcon) { throw 'No Explorer position available.' }
        if (!(Wait-Probe { $null -ne (Get-TestIcon $list) } 6)) { throw 'No desktop folder after takeover.' }
        Start-Sleep -Milliseconds 500
        $now = Get-TestIcon $list
        Write-Host "[position] Explorer=$($fixture.oldIcon) Tsuta=$now"
        # The taskbar moves from bottom to top. Horizontal placement must survive.
        $null -ne $now -and [Math]::Abs($now.Left-$fixture.oldIcon.Left) -lt $now.Width/2 -and
            [Math]::Abs($now.Top-$fixture.oldIcon.Top) -lt $now.Height*2
    }
    Test-Feature $Data 'minimizedExisting' {
        $bits = [DesktopPixels]::Arrange()
        Write-Host "[minimized] arrangement=$bits task=$([DesktopPixels]::GetTaskmanWindow()) old=$([DesktopPixels]::Position($fixture.form.Handle))"
        $fixture.existing = Get-DesktopPicture 'minimized-existing'
        ($bits -band 8) -ne 0 -and [DesktopPixels]::Outside($fixture.form.Handle)
    }
    Test-Feature $Data 'minimizedNew' {
        $fixture.form.WindowState = 'Normal'
        [Windows.Forms.Application]::DoEvents()
        $fixture.form.WindowState = 'Minimized'
        $ok = Wait-Probe { [DesktopPixels]::Outside($fixture.form.Handle) } 4
        Write-Host "[minimized] new=$([DesktopPixels]::Position($fixture.form.Handle))"
        $fixture.current = Get-DesktopPicture 'minimized'
        return $ok
    }
    if ($fixture.form) { $fixture.form.Close() }
    Test-Feature $Data 'minimizedPixels' {
        [Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 300
        $closed = Get-DesktopPicture 'closed'
        try {
            $existing = Compare-Region $closed $fixture.existing 4 ($fixture.height-94)
            $new = Compare-Region $closed $fixture.current 4 ($fixture.height-94)
            Write-Host "[minimized] pixels different from closed, before=$existing after=$new"
            $existing -eq 0 -and $new -eq 0
        } finally {
            $closed.Dispose()
            if ($fixture.current) { $fixture.current.Dispose() }
            if ($fixture.existing) { $fixture.existing.Dispose() }
        }
    }
    Test-Feature $Data 'selectionErased' { Test-Marquee $list }
    Test-Feature $Data 'movedIconErased' { Test-MoveIcon $list }
    Test-Feature $Data 'hiddenBin' {
        $count = [DesktopPixels]::Count($list)
        $fixture.registry.SetValue($fixture.bin,1,[Microsoft.Win32.RegistryValueKind]::DWord)
        $hidden = Wait-Probe { [DesktopPixels]::Count($list) -eq $count-1 -and $null -ne (Get-TestIcon $list) } 6
        $others = @($fixture.baseline.Name | Where-Object { $_ -ne 'Recycle Bin' })
        if ($others.Count -ne $count-1) { throw 'Expected Recycle Bin on the English runner.' }
        $image = Wait-IconPicture 'bin-hidden' $list $others
        $image.Dispose()
        Write-Host "[visibility] shown=$count hidden=$([DesktopPixels]::Count($list))"
        $fixture.registry.SetValue($fixture.bin,0,[Microsoft.Win32.RegistryValueKind]::DWord)
        $shown = Wait-Probe { [DesktopPixels]::Count($list) -eq $count -and $null -ne (Get-TestIcon $list) } 6
        $image = Wait-IconPicture 'bin-restored' $list $fixture.baseline.Name
        $image.Dispose()
        $hidden -and $shown
    }
    Test-Feature $Data 'wallpaperChanged' {
        [DesktopPixels]::Change($fixture.two)
        Test-Pattern 'changed' $fixture.second $list
    }
    Test-Feature $Data 'solid' {
        if (![DesktopPixels]::SetSysColors(1,[int[]]@(1),[uint32[]]@(0x60402E))) { throw 'SetSysColors failed.' }
        [DesktopPixels]::Change('')
        Test-Pattern 'solid' @('#2E4060','#2E4060') $list
    }
}
