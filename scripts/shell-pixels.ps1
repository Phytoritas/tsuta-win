# Called only from test-shell.ps1 on the disposable hosted Windows desktop.
if (!$Hosted -or $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_ACTIONS -ne 'true' -or
    $env:RUNNER_ENVIRONMENT -ne 'github-hosted') { throw 'Hosted shell test required.' }
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing.Common
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;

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
        if (!SystemParametersInfoW(20,0,path,3)) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
    }
    public static int Count(IntPtr list) {
        IntPtr count;
        if (SendMessageTimeoutW(list,0x1004,IntPtr.Zero,IntPtr.Zero,2,2000,out count)==IntPtr.Zero)
            throw new Exception("LVM_GETITEMCOUNT failed");
        return (int)count;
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
    $element = [System.Windows.Automation.AutomationElement]::FromHandle($List)
    $match = [System.Windows.Automation.PropertyCondition]::new(
        [System.Windows.Automation.AutomationElement]::NameProperty, $fixture.name)
    $item = $element.FindFirst([System.Windows.Automation.TreeScope]::Descendants,$match)
    if ($item -and !$item.Current.BoundingRectangle.IsEmpty) { return $item.Current.BoundingRectangle }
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
    $fixture.folder = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) $fixture.name
    [void][IO.Directory]::CreateDirectory($fixture.folder)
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
    if (!(Wait-Probe { $fixture.oldIcon = Get-TestIcon $oldList; $null -ne $fixture.oldIcon } 10)) {
        throw 'Explorer did not show the test folder.'
    }
}

function Restore-PixelFixture {
    if (!$fixture) { return }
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

function Test-Pattern([string]$Name,[string[]]$Colours) {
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
            return $true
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

function Start-DesktopDrag([IntPtr]$List,[int]$X,[int]$Y,[int]$ToX,[int]$ToY) {
    Move-Pointer $X $Y
    if (![DesktopPixels]::Over($List,$X,$Y) -or ![DesktopPixels]::Over($List,$ToX,$ToY)) {
        throw "Desktop does not cover ($X,$Y) to ($ToX,$ToY)."
    }
    [DesktopPixels]::Button($true)
    Start-Sleep -Milliseconds 60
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
        try { Start-DesktopDrag $List $x $y $targetX $targetY }
        finally { [DesktopPixels]::Button($false) }
        Move-Pointer ($targetX+90) ($targetY+60)
        $moved = Wait-Probe {
            $next = Get-TestIcon $List
            $next -and [Math]::Abs($next.Left-$rect.Left) -gt $rect.Width
        } 5
        $after = Get-DesktopPicture 'after-move'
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
    Test-Feature $Data 'wallpaper' { Test-Pattern 'picture' $fixture.first }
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
        Write-Host "[minimized] arrangement=$bits"
        ($bits -band 8) -ne 0 -and [DesktopPixels]::Outside($fixture.form.Handle)
    }
    Test-Feature $Data 'minimizedNew' {
        $fixture.form.WindowState = 'Normal'
        [Windows.Forms.Application]::DoEvents()
        $fixture.form.WindowState = 'Minimized'
        $ok = Wait-Probe { [DesktopPixels]::Outside($fixture.form.Handle) } 4
        $image = Get-DesktopPicture 'minimized'
        $image.Dispose()
        return $ok
    }
    if ($fixture.form) { $fixture.form.Close() }
    Test-Feature $Data 'selectionErased' { Test-Marquee $list }
    Test-Feature $Data 'movedIconErased' { Test-MoveIcon $list }
    Test-Feature $Data 'hiddenBin' {
        $count = [DesktopPixels]::Count($list)
        $fixture.registry.SetValue($fixture.bin,1,[Microsoft.Win32.RegistryValueKind]::DWord)
        $hidden = Wait-Probe { [DesktopPixels]::Count($list) -eq $count-1 -and $null -ne (Get-TestIcon $list) } 6
        $image = Get-DesktopPicture 'bin-hidden'
        $image.Dispose()
        Write-Host "[visibility] shown=$count hidden=$([DesktopPixels]::Count($list))"
        $fixture.registry.SetValue($fixture.bin,0,[Microsoft.Win32.RegistryValueKind]::DWord)
        $shown = Wait-Probe { [DesktopPixels]::Count($list) -eq $count -and $null -ne (Get-TestIcon $list) } 6
        $hidden -and $shown
    }
    Test-Feature $Data 'wallpaperChanged' {
        [DesktopPixels]::Change($fixture.two)
        Test-Pattern 'changed' $fixture.second
    }
    Test-Feature $Data 'solid' {
        if (![DesktopPixels]::SetSysColors(1,[int[]]@(1),[uint32[]]@(0x60402E))) { throw 'SetSysColors failed.' }
        [DesktopPixels]::Change('')
        Test-Pattern 'solid' @('#2E4060','#2E4060')
    }
}
