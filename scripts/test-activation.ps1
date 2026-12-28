# pwsh -NoProfile -STA -File scripts/test-activation.ps1 -Hosted -Bin bin
# A fresh, private Actions job only. Keep Explorer and change just the Tasks switch.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Bin, [switch]$Hosted)
$ErrorActionPreference = 'Stop'
if (!$Hosted -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_OS -ne 'Windows' -or
    $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or !$env:GITHUB_EVENT_PATH -or
    $env:TSUTA_HOME -or $env:TRELLIS_HOME -or $env:TRELLIS_TEST_PIPE) {
    throw 'Use -Hosted on a fresh GitHub-hosted Windows runner without trial overrides.'
}
$repo = (Get-Content -LiteralPath $env:GITHUB_EVENT_PATH -Raw | ConvertFrom-Json -AsHashtable).repository
if ($repo.private -isnot [bool] -or !$repo.private -or $repo.full_name -ne $env:GITHUB_REPOSITORY) {
    throw 'The activation check requires a private Actions repository.'
}
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$session = [Diagnostics.Process]::GetCurrentProcess().SessionId
if (![Security.Principal.WindowsPrincipal]::new($identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator) -or
    ![Environment]::Is64BitProcess -or ![Environment]::UserInteractive -or !$session -or
    [Threading.Thread]::CurrentThread.GetApartmentState() -ne 'STA') {
    throw 'UNAVAILABLE. Need an elevated interactive x64 desktop and pwsh -STA. Neither shortcut was verified.'
}
$sid = $identity.User.Value
$protected = Join-Path $env:ProgramFiles "Tsuta Win\Components\$sid"
$profileDir = Join-Path $env:LOCALAPPDATA 'Tsuta Win'
$historyFile = Join-Path $profileDir 'run.json'
$record = 'HKLM:\SOFTWARE\Tsuta Win\Components'
$uacName = 'UserAccountControlSettings.exe'
$uacPath = Join-Path ([Environment]::SystemDirectory) $uacName
$surrogatePath = Join-Path ([Environment]::SystemDirectory) 'dllhost.exe'
$win = (Resolve-Path -LiteralPath (Join-Path $Bin 'tsuta-win.exe')).Path
$package = (Resolve-Path -LiteralPath (Join-Path $Bin 'tsuta-components.exe')).Path
foreach ($file in 'tsuta-win.exe','tsuta-tools.exe','tsuta-trellis.exe','tsuta-components.exe') {
    if (!(Test-Path -LiteralPath (Join-Path $Bin $file) -PathType Leaf)) { throw "Missing $file" }
}
foreach ($path in $record,'HKCU:\SOFTWARE\Tsuta Win\Components',$protected,$profileDir,
                    (Join-Path $env:LOCALAPPDATA 'Programs\Tsuta Win')) {
    if (Test-Path -LiteralPath $path) { throw 'Existing Tsuta installation or profile. Use a fresh job.' }
}
if (Get-Process -Name tsuta-win,tsuta-tools,tsuta-trellis,tsuta-components,Taskmgr,UserAccountControlSettings -ErrorAction Ignore) {
    throw 'A test target is already running. Refusing to reuse an unrelated process.'
}

Add-Type -AssemblyName System.Windows.Forms
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
public static class ActivationProbe {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr hwnd, int how);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr root, IntPtr after, string cls, string title);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder text, int length);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int length);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr GetProp(IntPtr hwnd, string key);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeoutW(IntPtr hwnd, uint msg, IntPtr w, IntPtr l,
        uint flags, uint timeout, out IntPtr result);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr hwnd, int key, out int value, int size);
    [DllImport("user32.dll")] static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr tag);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, int x, int y, uint data, UIntPtr tag);
    [StructLayout(LayoutKind.Sequential)] struct Point { public int x, y; }
    [DllImport("user32.dll")] static extern bool GetCursorPos(out Point point);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point point);
    public static int Owner(IntPtr hwnd) {
        GetWindowThreadProcessId(hwnd, out int pid);
        return pid;
    }
    public static bool InFront(IntPtr hwnd) {
        return hwnd!=IntPtr.Zero && hwnd==GetForegroundWindow() && IsWindowVisible(hwnd) && !IsIconic(hwnd)
            && (DwmGetWindowAttribute(hwnd,14,out int cloaked,4)<0 || cloaked==0);
    }
    public static bool Responsive(IntPtr hwnd) =>
        SendMessageTimeoutW(hwnd,0,IntPtr.Zero,IntPtr.Zero,2,2000,out _)!=IntPtr.Zero;
    public static bool BarReady(int pid) {
        IntPtr w=IntPtr.Zero;
        while ((w=FindWindowEx(IntPtr.Zero,w,"Tsuta Shell Listener",null))!=IntPtr.Zero)
            if (Owner(w)==pid && GetProp(w,"Tsuta.Win.SettingsReceiver").ToInt64()==1) return true;
        return false;
    }
    public static IntPtr[] Frames(string cls, int pid) {
        var frames=new System.Collections.Generic.List<IntPtr>();
        IntPtr w=IntPtr.Zero;
        while ((w=FindWindowEx(IntPtr.Zero,w,cls,null))!=IntPtr.Zero)
            if ((pid==0 || Owner(w)==pid) && IsWindowVisible(w)) frames.Add(w);
        return frames.ToArray();
    }
    // Snapshot even hidden dialogs. A pre-existing frame becoming visible is
    // not evidence of a new launch and must never receive our WM_CLOSE.
    public static IntPtr[] Dialogs() {
        var dialogs=new System.Collections.Generic.List<IntPtr>();
        foreach (string cls in new[] {"NativeHWNDHost","#32770"}) {
            IntPtr w=IntPtr.Zero;
            while ((w=FindWindowEx(IntPtr.Zero,w,cls,null))!=IntPtr.Zero) dialogs.Add(w);
        }
        return dialogs.ToArray();
    }
    public static bool UacDialog(IntPtr hwnd, int pid, bool surrogate, string[] captions) {
        if (pid<=0 || Owner(hwnd)!=pid || !IsWindowVisible(hwnd)) return false;
        var text=new StringBuilder(512);
        if (GetClassName(hwnd,text,text.Capacity)==0) return false;
        string cls=text.ToString();
        if (cls!="NativeHWNDHost" && (surrogate || cls!="#32770")) return false;
        text.Clear();
        if (GetWindowText(hwnd,text,text.Capacity)==0) return false;
        string title=text.ToString().Trim();
        return title.Length>0 && Array.Exists(captions,c=>String.Equals(c,title,StringComparison.OrdinalIgnoreCase));
    }
    public static bool CloseUac(IntPtr hwnd, int pid, bool surrogate, string[] captions) =>
        UacDialog(hwnd,pid,surrogate,captions) && Owner(hwnd)==pid && PostMessageW(hwnd,0x10,IntPtr.Zero,IntPtr.Zero);
    public static IntPtr Tasks() {
        var frames=Frames("TsutaTools",0);
        if (frames.Length>1) throw new InvalidOperationException("Duplicate Tsuta Tools frames.");
        if (frames.Length==0) return IntPtr.Zero;
        // Tool::Tasks.icon_id()*2, plus one for an elevated window.
        long tag=GetProp(frames[0],"Tsuta.Win.Tool").ToInt64();
        return tag==206 || tag==207 ? frames[0] : IntPtr.Zero;
    }
    public static void ClickFixture(IntPtr hwnd) {
        if (!GetCursorPos(out Point p) || WindowFromPoint(p)!=hwnd)
            throw new InvalidOperationException("The fixture is obscured. No mouse input sent.");
        mouse_event(2|4,0,0,0,UIntPtr.Zero);
    }
    public static void Shortcut(IntPtr fixture, bool tasks) {
        if (!InFront(fixture)) throw new InvalidOperationException("Fixture lost focus before input.");
        byte first = tasks ? (byte)0x11 : (byte)0x5b;
        uint flags = tasks ? 0u : 1u;
        keybd_event(first,0,flags,UIntPtr.Zero);
        if (tasks) keybd_event(0x10,0,0,UIntPtr.Zero);
        try {
            Thread.Sleep(100);
            if (!InFront(fixture)) throw new InvalidOperationException("Fixture lost focus during input.");
            byte key = tasks ? (byte)0x1b : (byte)0x52;
            keybd_event(key,0,0,UIntPtr.Zero);
            keybd_event(key,0,2,UIntPtr.Zero);
            Thread.Sleep(120);
        } finally {
            if (tasks) keybd_event(0x10,0,2,UIntPtr.Zero);
            keybd_event(first,0,flags|2,UIntPtr.Zero);
        }
    }
    // Only the foreground Tsuta sheet receives text or Enter. Never send a
    // system-wide Enter that could be delivered to a subsequent Windows dialog.
    public static void Submit(IntPtr sheet, int pid, string command) {
        void Send(uint message,int value) {
            if (!InFront(sheet) || Owner(sheet)!=pid || !PostMessageW(sheet,message,(IntPtr)value,(IntPtr)1))
                throw new InvalidOperationException("Lost the Run sheet.");
        }
        foreach (char c in command) Send(0x102,c);
        Send(0x100,0x0d);
    }
}
'@

$explorer = [ActivationProbe]::Owner([ActivationProbe]::GetShellWindow())
if (!$explorer -or (Get-Process -Id $explorer).Path -ne (Join-Path $env:windir 'explorer.exe')) {
    throw 'UNAVAILABLE. No interactive Explorer desktop. Neither shortcut was verified.'
}
$failures = [Collections.Generic.List[string]]::new()
function Invoke-Check([string]$Label, [scriptblock]$Action) {
    try { & $Action }
    catch {
        $failures.Add($Label)
        Write-Warning "$Label at line $($_.InvocationInfo.ScriptLineNumber) - $($_.Exception.Message)"
    }
}
function Invoke-Checked([string]$File, [string[]]$Arguments) {
    $child = Start-Process -FilePath $File -ArgumentList $Arguments -PassThru -WindowStyle Hidden
    try {
        if (!$child.WaitForExit(90000)) { throw 'Command timed out.' }
        if ($child.ExitCode) { throw "Command failed with exit code $($child.ExitCode)." }
    } finally { $child.Dispose() }
}
function Wait-Activation([string]$Step, [scriptblock]$Ready, [int]$Seconds=15) {
    $timeout = [Diagnostics.Stopwatch]::StartNew()
    do {
        [Windows.Forms.Application]::DoEvents()
        if ($bar.HasExited -or [ActivationProbe]::Owner([ActivationProbe]::GetShellWindow()) -ne $explorer) {
            throw "Lost the replacement bar or Explorer during $Step."
        }
        if (& $Ready) { return }
        Start-Sleep -Milliseconds 40
    } while ($timeout.Elapsed.TotalSeconds -lt $Seconds)
    $front = [ActivationProbe]::Owner([ActivationProbe]::GetForegroundWindow())
    throw "$Step timed out. Foreground PID $front."
}
function Set-FixtureFocus {
    $fixture.Activate()
    [Windows.Forms.Application]::DoEvents()
    if (![ActivationProbe]::InFront($fixture.Handle)) {
        # Windows can reject Activate after a different process received input.
        # Click only this empty form and remove topmost before the test.
        $fixture.TopMost = $true
        try {
            [Windows.Forms.Application]::DoEvents()
            [Windows.Forms.Cursor]::Position = $fixture.PointToScreen([Drawing.Point]::new(100,80))
            [ActivationProbe]::ClickFixture($fixture.Handle)
            Wait-Activation 'fixture click' { [ActivationProbe]::InFront($fixture.Handle) } 3
        } finally { $fixture.TopMost = $false }
    }
    Wait-Activation 'foreground fixture' { [ActivationProbe]::InFront($fixture.Handle) } 3
}
function Test-TaskShortcut {
    $window = [IntPtr]::Zero
    $owner = 0
    foreach ($phase in 'cold','covered','minimized') {
        if ($phase -eq 'minimized') {
            if (![ActivationProbe]::ShowWindowAsync($window,6)) { throw 'Could not minimize Task Manager.' }
            Wait-Activation 'minimize' { [ActivationProbe]::IsIconic($window) } 4
        }
        Set-FixtureFocus
        if ([ActivationProbe]::Tasks() -ne $window -or ($owner -and
            ([ActivationProbe]::Owner($window) -ne $owner -or [ActivationProbe]::IsIconic($window) -ne ($phase -eq 'minimized')))) {
            throw "Wrong starting frame for $phase."
        }
        [ActivationProbe]::Shortcut($fixture.Handle,$true)
        Wait-Activation "Ctrl+Shift+Esc ($phase)" {
            $current = [ActivationProbe]::Tasks()
            if ($owner -and $current -ne $window) { throw 'The original Task Manager was replaced.' }
            [ActivationProbe]::InFront($current)
        }
        if (!$owner) {
            $window = [ActivationProbe]::Tasks()
            $owner = [ActivationProbe]::Owner($window)
            if (!$owner) { throw 'The initial Task Manager disappeared.' }
        }
        # A short-lived forwarding process is normal. A second window, a
        # persistent second instance or Windows Task Manager is not.
        $stable = [Diagnostics.Stopwatch]::StartNew()
        Wait-Activation "steady foreground ($phase)" {
            if ([ActivationProbe]::Tasks() -ne $window -or [ActivationProbe]::Owner($window) -ne $owner -or
                ![ActivationProbe]::InFront($window)) { throw 'Task Manager lost foreground or changed identity.' }
            if ($stable.ElapsedMilliseconds -lt 750) { return $false }
            $apps = @(Get-Process -Name tsuta-tools,Taskmgr -ErrorAction Ignore | Where-Object SessionId -eq $session)
            if ($apps.Count -ne 1 -or $apps[0].Id -ne $owner) { return $false }
            if ($apps[0].Path -ne $tools) { throw 'Task Manager path inaccessible or not the protected Tsuta tool.' }
            return $true
        } 5
        if (![ActivationProbe]::Responsive($window)) { throw 'Task Manager is not responding.' }
        Write-Host "Ctrl+Shift+Esc $phase PID=$owner HWND=$window"
    }
}
function Get-UacDialog([IntPtr]$Window) {
    $owner = [ActivationProbe]::Owner($Window)
    if (!$owner) { return }
    $app = Get-Process -Id $owner -ErrorAction Ignore
    if (!$app) { return }
    try {
        if ($app.SessionId -ne $session -or $app.ProcessName -notin 'dllhost','UserAccountControlSettings') { return }
        $surrogate = $app.ProcessName -eq 'dllhost'
        $expected = if ($surrogate) { $surrogatePath } else { $uacPath }
        if ($app.Path -ne $expected -or ![ActivationProbe]::UacDialog($Window,$owner,$surrogate,$uac.captions)) { return }
        # The host can outlive this dialog or serve several windows.
        return @{ window=$Window; owner=$owner; surrogate=$surrogate; started=$app.StartTime }
    } finally { $app.Dispose() }
}
function Test-UacShortcut {
    if (Get-Process -Name UserAccountControlSettings -ErrorAction Ignore) { throw 'UAC was already running.' }
    # Match English Server and Korean client captions. Also accept the local
    # display name from the system launcher, never the name of COM Surrogate.
    $uac.captions = @('User Account Control Settings','Change User Account Control settings','User Account Control',
                       '사용자 계정 컨트롤 설정','사용자 계정 컨트롤 설정 변경','사용자 계정 컨트롤')
    if (Test-Path -LiteralPath $uacPath -PathType Leaf) {
        $description = [Diagnostics.FileVersionInfo]::GetVersionInfo($uacPath).FileDescription
        if ($description) { $uac.captions += $description.Trim() }
    }
    Set-FixtureFocus
    $before = [ActivationProbe]::Frames('TsutaWin',$bar.Id)
    [ActivationProbe]::Shortcut($fixture.Handle,$false)
    Wait-Activation 'Tsuta Win+R sheet' {
        $front = [ActivationProbe]::GetForegroundWindow()
        $front -notin $before -and $front -in [ActivationProbe]::Frames('TsutaWin',$bar.Id) -and [ActivationProbe]::InFront($front)
    }
    $sheet = [ActivationProbe]::GetForegroundWindow()
    if ($sheet -in $before -or $sheet -notin [ActivationProbe]::Frames('TsutaWin',$bar.Id)) {
        throw 'Tsuta Run lost focus. No command sent.'
    }
    $uac.before = [ActivationProbe]::Dialogs()
    foreach ($window in $uac.before) {
        if (Get-UacDialog $window) { throw 'UAC settings already visible. No command sent.' }
    }
    [ActivationProbe]::Submit($sheet,$bar.Id,$uacName)
    Wait-Activation 'exact Tsuta Run command' {
        $lines = @([IO.File]::ReadAllText($historyFile) | ConvertFrom-Json)
        $lines.Count -eq 1 -and $lines[0] -ceq $uacName
    }
    Write-Host "Tsuta Run accepted $uacName. Checking the actual foreground window."
    if (!(Test-Path -LiteralPath $uacPath -PathType Leaf)) { throw 'UNAVAILABLE. This image lacks the UAC settings program.' }
    $stable = [Diagnostics.Stopwatch]::new()
    Wait-Activation 'UAC settings GUI (Run history alone is insufficient)' {
        $front = [ActivationProbe]::GetForegroundWindow()
        $dialog = if ($front -notin $uac.before -and [ActivationProbe]::InFront($front)) { Get-UacDialog $front }
        if (!$dialog) { $stable.Reset(); return $false }
        if ($uac.shown -and ($dialog.window -ne $uac.shown.window -or $dialog.owner -ne $uac.shown.owner -or
            $dialog.started -ne $uac.shown.started)) { throw 'UAC settings changed identity during activation.' }
        $uac.shown = $dialog
        if (!$stable.IsRunning) { $stable.Start() }
        $stable.ElapsedMilliseconds -ge 500 -and [ActivationProbe]::Responsive($front) -and [ActivationProbe]::InFront($front)
    }
    Write-Host "UAC settings in foreground PID=$($uac.shown.owner) HWND=$($uac.shown.window) surrogate=$($uac.shown.surrogate)"
}
function Close-UacDialog {
    $shown = $uac.shown
    if (!$shown -or ![ActivationProbe]::IsWindowVisible($shown.window)) { return }
    $current = Get-UacDialog $shown.window
    if (!$current -or $shown.window -in $uac.before -or $current.owner -ne $shown.owner -or
        $current.started -ne $shown.started -or $current.surrogate -ne $shown.surrogate) {
        throw 'UAC dialog identity changed. Refusing to close it.'
    }
    if (![ActivationProbe]::CloseUac($shown.window,$shown.owner,$shown.surrogate,$uac.captions)) {
        throw 'Could not dismiss the verified UAC dialog.'
    }
    Wait-Activation 'UAC dialog close' {
        ![ActivationProbe]::IsWindowVisible($shown.window) -or [ActivationProbe]::Owner($shown.window) -ne $shown.owner
    } 8
}
function Close-TaskManager {
    foreach ($app in @(Get-Process -Name tsuta-tools -ErrorAction Ignore)) {
        try {
            if ($app.HasExited) { continue }
            [void]$app.Handle
            if ($app.SessionId -ne $session -or $app.Path -ne $tools) { throw 'Refusing to close an unrelated tool.' }
            if (!$app.CloseMainWindow() -and !$app.HasExited) { throw 'Could not close Task Manager.' }
            if (!$app.WaitForExit(8000) -or $app.ExitCode) { throw 'Task Manager did not exit normally.' }
        } finally { $app.Dispose() }
    }
}

$quiet = '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART',"/OWNER=$sid"
$fixture = [Windows.Forms.Form]::new()
$fixture.Text = 'Activation fixture'
$fixture.StartPosition = 'CenterScreen'
$fixture.Size = [Drawing.Size]::new(420,240)
$bar = $null
$tools = $null
$uac = @{ shown=$null }
$installAttempted = $false
try {
    # Skip the first-run card and start with an empty Tsuta-only Run history.
    [void][IO.Directory]::CreateDirectory($profileDir)
    [IO.File]::WriteAllText((Join-Path $profileDir 'settings.json'),'{"welcomed":true}')
    [IO.File]::WriteAllText($historyFile,'[]')
    $installAttempted = $true
    Invoke-Checked $package ($quiet + '/PARTS=32')
    $bundle = @(Get-ChildItem -LiteralPath $protected -Directory)
    if ($bundle.Count -ne 1 -or $bundle[0].Name -notmatch '^[0-9a-f]{64}$') { throw 'Unexpected protected bundle.' }
    foreach ($file in 'tsuta-win.exe','tsuta-tools.exe') {
        if ((Get-FileHash -LiteralPath (Join-Path $Bin $file)).Hash -ne
            (Get-FileHash -LiteralPath (Join-Path $bundle[0].FullName $file)).Hash) { throw "Wrong packaged $file" }
    }
    $tools = Join-Path $bundle[0].FullName 'tsuta-tools.exe'
    $bar = [Diagnostics.Process]::Start($win,'--replace-bar')
    Wait-Activation 'replacement bar and keyboard listener' {
        [ActivationProbe]::BarReady($bar.Id) -and [ActivationProbe]::Frames('TsutaWin',$bar.Id).Length -gt 0
    } 25
    $fixture.Show()
    Invoke-Check 'Task Manager' { Test-TaskShortcut }
    Invoke-Check 'UAC settings' { Test-UacShortcut }
} finally {
    $fixture.Dispose()
    if ($bar) {
        Invoke-Check 'UAC close' { Close-UacDialog }
        Invoke-Check 'Task Manager close' { Close-TaskManager }
        Invoke-Check 'bar shutdown' {
            if (!$bar.HasExited) { Invoke-Checked $win @('--quit') }
            if (!$bar.WaitForExit(15000) -or $bar.ExitCode -or
                [ActivationProbe]::Owner([ActivationProbe]::GetShellWindow()) -ne $explorer) { throw 'Bar or Explorer recovery failed.' }
        }
        $bar.Dispose()
    }
    if ($installAttempted) {
        Invoke-Check 'Tasks removal' {
            Invoke-Checked $package ($quiet + '/PARTS=0')
            if ((Test-Path -LiteralPath $protected) -or (Test-Path -LiteralPath $record)) { throw 'Tasks registration remains.' }
        }
    }
}
if ($failures.Count) { throw "Activation checks failed or unverified — $($failures -join ', ')" }
Write-Host 'Checked foreground, single-instance reuse, restore, exact UAC launch and cleanup.'
