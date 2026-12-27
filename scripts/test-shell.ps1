# Run on a disposable hosted Windows desktop only. No persistent shell selection.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Bin, [switch]$Hosted)
$ErrorActionPreference = 'Stop'
if (!$Hosted -or $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_ACTIONS -ne 'true' -or
    $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'This test changes the live shell. Use -Hosted on a disposable Windows Actions runner.'
}
$exe = (Resolve-Path -LiteralPath (Join-Path $Bin 'tsuta-win.exe')).Path
if ($env:TSUTA_HOME) { throw 'Use a fresh runner without TSUTA_HOME. Trial mode suppresses keyboard hooks.' }
if (Get-Process -Name tsuta-win -ErrorAction Ignore) { throw 'A different Tsuta session is already active.' }
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading.Tasks;
public static class ShellProbe {
    [DllImport("user32.dll")] public static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] static extern bool SystemParametersInfoW(uint action, uint value, out int data, uint flags);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr root, IntPtr after, string cls, string title);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr hwnd, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] static extern int GetKeyboardLayoutList(int n, IntPtr layouts);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr GetProp(IntPtr hwnd, string name);
    [DllImport("user32.dll")] static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr tag);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, EnumWindow visit, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumWindow visit, IntPtr data);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr window, System.Text.StringBuilder name, int size);
    delegate bool EnumWindow(IntPtr hwnd, IntPtr data);
    [DllImport("imm32.dll")] static extern IntPtr ImmGetContext(IntPtr hwnd);
    [DllImport("imm32.dll")] static extern bool ImmReleaseContext(IntPtr hwnd, IntPtr himc);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr hwnd, int what, out int value, int size);
    [DllImport("shell32.dll")] static extern UIntPtr SHAppBarMessage(uint msg, ref Bar info);
    [DllImport("shell32.dll")] static extern int SHQueryUserNotificationState(out int state);
    [DllImport("user32.dll")] static extern IntPtr LoadIconW(IntPtr instance, IntPtr resource);
    [DllImport("shell32.dll")] static extern bool Shell_NotifyIconW(uint action, ref Icon icon);
    [DllImport("shell32.dll")] static extern int SHGetPropertyStoreForWindow(IntPtr hwnd, ref Guid iid, out IPropertyStore store);
    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("886d8eeb-8cf2-4446-8d02-cdba1dbdcf99")] interface IPropertyStore {
        void GetCount(out uint count);
        void GetAt(uint index, out Property key);
        void GetValue(ref Property key, out Variant value);
        void SetValue(ref Property key, ref Variant value);
        void Commit();
    }
    [StructLayout(LayoutKind.Sequential)] struct Property { public Guid guid; public uint id; }
    [StructLayout(LayoutKind.Explicit,Size=24)] struct Variant {
        [FieldOffset(0)] public ushort type;
        [FieldOffset(8)] public IntPtr value;
    }
    public static void Group(IntPtr window, string name) {
        Guid iid=typeof(IPropertyStore).GUID;
        IPropertyStore store;
        Marshal.ThrowExceptionForHR(SHGetPropertyStoreForWindow(window,ref iid,out store));
        Property key=new Property { guid=new Guid("9f4c2855-9f79-4b39-a8d0-e1d42de1d5f3"), id=5 };
        Variant value=new Variant();
        try {
            if (!String.IsNullOrEmpty(name)) {
                value.type=31;
                value.value=Marshal.StringToCoTaskMemUni(name);
            }
            store.SetValue(ref key,ref value);
        } finally {
            if (value.value!=IntPtr.Zero) Marshal.FreeCoTaskMem(value.value);
            Marshal.ReleaseComObject(store);
        }
    }
    [StructLayout(LayoutKind.Sequential,CharSet=CharSet.Unicode)] struct Icon {
        public int size; public IntPtr hwnd; public int id, flags, callback; public IntPtr picture;
        [MarshalAs(UnmanagedType.ByValTStr,SizeConst=128)] public string tip;
        public int state, mask;
        [MarshalAs(UnmanagedType.ByValTStr,SizeConst=256)] public string text;
        public int version;
        [MarshalAs(UnmanagedType.ByValTStr,SizeConst=64)] public string title;
        public int info; public Guid guid; public IntPtr balloon;
    }
    [StructLayout(LayoutKind.Sequential)] struct Bar {
        public int size; public IntPtr hwnd; public int callback, edge, x, y, right, bottom; public IntPtr parameter;
    }
    [ComImport, Guid("aa509086-5ca9-4c25-8f95-589d3c07b48a")] class DesktopManager {}
    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("a5cd92ff-29be-454c-8d04-d82879fb3f1b")] interface IVirtualDesktopManager {
        [PreserveSig] int IsWindowOnCurrentVirtualDesktop(IntPtr window, out int current);
        [PreserveSig] int GetWindowDesktopId(IntPtr window, out Guid id);
    }
    [ComImport, Guid("45ba127d-10a8-46ea-8ab7-56ea9078943c")] class Activation {}
    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("2e941141-7f97-4756-ba1d-9decde894a3d")] interface IActivation {
        [PreserveSig] int ActivateApplication([MarshalAs(UnmanagedType.LPWStr)]string id, [MarshalAs(UnmanagedType.LPWStr)]string args, int flags, out int pid);
    }
    // These calls can wait on a service in the very shell being tested.
    // Pump the UI and let the supervisor continue if a provider stalls.
    public static Task<string> Settings() => Task.Run(() => {
        try {
            using (var process = System.Diagnostics.Process.Start(
                new System.Diagnostics.ProcessStartInfo("ms-settings:") { UseShellExecute = true })) {
                return "dispatched";
            }
        } catch (Exception e) {
            return "0x" + e.HResult.ToString("X8") + " " + e.Message;
        }
    });
    public static Task<int> Activate(string id) => Task.Run(() => {
        int pid;
        int hr = ((IActivation)new Activation()).ActivateApplication(id, "", 2, out pid);
        return hr < 0 ? hr : pid;
    });
    public static int Owner(IntPtr hwnd) {
        int pid;
        GetWindowThreadProcessId(hwnd, out pid);
        return pid;
    }
    public static IntPtr Child(IntPtr root, string cls) {return FindWindowEx(root,IntPtr.Zero,cls,null);}
    public static int Shell() {return Owner(GetShellWindow());}
    public static int Tray() {return Owner(Child(IntPtr.Zero,"Shell_TrayWnd"));}
    public static uint Value(string name) {return unchecked((uint)GetProp(GetShellWindow(),"Tsuta.Win."+name).ToInt64());}
    public static uint Immersive() {return Value("Immersive");}
    public static int Front() {return Owner(GetForegroundWindow());}
    // Only the disposable runner uses this probe. Titles can contain paths,
    // clipboard contents and other input, so never include them in a report.
    public class Window {
        public long hwnd;
        public int pid, cloaked;
        public string process, cls;
        public bool visible, iconic;
        public int[] hosted;
    }
    public static Window Describe(IntPtr hwnd) {
        var w = new Window { hwnd=hwnd.ToInt64(), pid=Owner(hwnd), visible=IsWindowVisible(hwnd), iconic=IsIconic(hwnd) };
        if (hwnd==IntPtr.Zero) return w;
        try { using(var p=System.Diagnostics.Process.GetProcessById(w.pid)) w.process=p.ProcessName; }
        catch (Exception) { w.process="<exited>"; }
        var name=new System.Text.StringBuilder(256);
        GetClassName(hwnd,name,name.Capacity);
        w.cls=name.ToString();
        if(DwmGetWindowAttribute(hwnd,14,out w.cloaked,4)<0) w.cloaked=-1;
        if(w.process=="ApplicationFrameHost" || w.cls=="ApplicationFrameWindow") {
            var owners=new System.Collections.Generic.HashSet<int>();
            EnumChildWindows(hwnd,delegate(IntPtr child, IntPtr unused){
                int childPid=Owner(child);
                if(childPid>0 && childPid!=w.pid) owners.Add(childPid);
                return true;
            },IntPtr.Zero);
            w.hosted=new int[owners.Count];
            owners.CopyTo(w.hosted);
        }
        return w;
    }
    public static Window[] Windows() {
        var items=new System.Collections.Generic.List<Window>();
        EnumWindows(delegate(IntPtr hwnd, IntPtr unused) {
            var w=Describe(hwnd);
            if (w.visible || w.process=="SystemSettings" || w.process=="ApplicationFrameHost") items.Add(w);
            return true;
        },IntPtr.Zero);
        return items.ToArray();
    }
    public static Task<int> Notifications() => Task.Run(() => {
        int value;
        int hr=SHQueryUserNotificationState(out value);
        return hr<0 ? hr : value;
    });
    public static int WindowsSnap() {
        int value;
        return SystemParametersInfoW(130,0,out value,0) ? value : -1;
    }
    public static void Chord(byte modifier, byte key) {
        keybd_event(modifier,0,0,UIntPtr.Zero);
        System.Threading.Thread.Sleep(100);
        keybd_event(key,0,0,UIntPtr.Zero);
        keybd_event(key,0,2,UIntPtr.Zero);
        System.Threading.Thread.Sleep(120);
        keybd_event(modifier,0,2,UIntPtr.Zero);
    }
    public static Task<bool> Switch() => Task.Run(() => { Chord(0x12,0x09); return true; });
    public static void DesktopKey(byte key) {
        uint ext = key==0x25 || key==0x27 ? 1u : 0u;
        keybd_event(0x5b,0,1,UIntPtr.Zero);
        keybd_event(0xa2,0,0,UIntPtr.Zero);
        keybd_event(key,0,ext,UIntPtr.Zero);
        keybd_event(key,0,ext|2,UIntPtr.Zero);
        keybd_event(0xa2,0,2,UIntPtr.Zero);
        keybd_event(0x5b,0,3,UIntPtr.Zero);
    }
    public static bool Icons() {
        var view = Child(GetShellWindow(), "SHELLDLL_DefView");
        var list = Child(view,"SysListView32");
        return view!=IntPtr.Zero && IsWindowVisible(list) && Owner(list)==Shell();
    }
    public static Task<bool> Reserved() => Task.Run(() => {
        var data = new Bar();
        data.size = Marshal.SizeOf(data);
        return SHAppBarMessage(5, ref data) != UIntPtr.Zero && data.edge==1 && data.right>data.x && data.bottom>data.y;
    });
    public static IntPtr AppWindow(int pid) {
        if(pid<=0) return IntPtr.Zero;
        var w = IntPtr.Zero;
        while ((w=FindWindowEx(IntPtr.Zero,w,null,null))!=IntPtr.Zero) {
            int cloaked;
            if(!IsWindowVisible(w) || IsIconic(w) || (DwmGetWindowAttribute(w,14,out cloaked,4)==0 && cloaked!=0)) continue;
            if(Owner(w)==pid) return w;
            // Windows 10 hosts a package's child window in ApplicationFrameHost.
            bool seen=false;
            EnumChildWindows(w,delegate(IntPtr child,IntPtr unused){
                seen=Owner(child)==pid && IsWindowVisible(child);
                return !seen;
            },IntPtr.Zero);
            if(seen) return w;
        }
        return IntPtr.Zero;
    }
    public static bool CloseFrame(int pid, IntPtr frame) {
        return frame!=IntPtr.Zero && AppWindow(pid)==frame && PostMessageW(frame,0x10,IntPtr.Zero,IntPtr.Zero);
    }
    public static Task<bool> BarClient(IntPtr window) => Task.Run(() => {
        Bar old=new Bar();
        old.size=Marshal.SizeOf(old);
        if (SHAppBarMessage(5,ref old)==UIntPtr.Zero) return false;
        Bar ours=old;
        ours.hwnd=window;
        ours.callback=0x8001;
        if (SHAppBarMessage(0,ref ours)==UIntPtr.Zero) return false;
        try {
            int height=old.bottom-old.y;
            if (SHAppBarMessage(2,ref ours)==UIntPtr.Zero || ours.y!=old.bottom) return false;
            ours.bottom=ours.y+height;
            return SHAppBarMessage(3,ref ours)!=UIntPtr.Zero && ours.y==old.bottom && ours.bottom>ours.y;
        } finally { SHAppBarMessage(1,ref ours); }
    });
    public static Task<bool> TrayClient(IntPtr window) => Task.Run(() => {
        Icon icon=new Icon();
        icon.size=Marshal.SizeOf(icon);
        icon.hwnd=window;
        icon.flags=7;
        icon.callback=0x8002;
        icon.picture=LoadIconW(IntPtr.Zero,new IntPtr(32516));
        icon.id=1;
        icon.tip="Shell probe";
        if (icon.picture==IntPtr.Zero || !Shell_NotifyIconW(0,ref icon)) return false;
        try {
            icon.version=4;
            if (!Shell_NotifyIconW(4,ref icon)) return false;
            icon.tip="Updated probe";
            icon.flags=4;
            return Shell_NotifyIconW(1,ref icon);
        } finally { Shell_NotifyIconW(2,ref icon); }
    });
    public class Membership {
        public string activationHr, currentHr, idHr;
        public int current;
        public Guid id;
        public bool success;
    }
    public static Task<Membership> Virtual(IntPtr window) => Task.Run(() => {
        var result = new Membership();
        IVirtualDesktopManager manager;
        try {
            manager = (IVirtualDesktopManager)new DesktopManager();
            result.activationHr="0x00000000";
        } catch(Exception e) {
            result.activationHr="0x" + e.HResult.ToString("X8");
            return result;
        }
        try {
            int current = manager.IsWindowOnCurrentVirtualDesktop(window,out result.current);
            int desktop = manager.GetWindowDesktopId(window,out result.id);
            result.currentHr="0x"+current.ToString("X8");
            result.idHr="0x"+desktop.ToString("X8");
            result.success=current>=0 && result.current!=0 && desktop>=0 && result.id!=Guid.Empty;
            return result;
        } finally { Marshal.ReleaseComObject(manager); }
    });
    public static int Layouts() {return GetKeyboardLayoutList(0,IntPtr.Zero);}
    public static bool Ime(IntPtr hwnd) {
        var himc = ImmGetContext(hwnd);
        if (himc==IntPtr.Zero) return false;
        ImmReleaseContext(hwnd,himc);
        return true;
    }
}
'@
function Wait-Probe([scriptblock]$Ready, [int]$Seconds=20) {
    $until = [DateTime]::UtcNow.AddSeconds($Seconds)
    do {
        [System.Windows.Forms.Application]::DoEvents()
        if (& $Ready) { return $true }
        Start-Sleep -Milliseconds 100
    } until ([DateTime]::UtcNow -gt $until)
    return $false
}
# Only the initial host/session guards abort. Once a probe starts, collect
# errors independently so an unavailable app cannot bypass shell recovery.
$failures = [Collections.Generic.List[string]]::new()
function Add-Failure([string]$Label, [string]$Detail) {
    if (!$failures.Contains($Label)) { $failures.Add($Label) }
    Write-Warning "$Label - $Detail"
}
function Invoke-Check([string]$Label, [scriptblock]$Check) {
    try { & $Check }
    catch { Add-Failure $Label "$($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))" }
}
function Receive-Probe($Work) {
    if (!(Wait-Probe { $Work.IsCompleted } 15)) { throw 'Shell API timed out.' }
    return $Work.GetAwaiter().GetResult()
}
function Show-Probe([string]$Stage, [switch]$List) {
    Invoke-Check "$Stage diagnostics" {
        $values = [ordered]@{}
        foreach ($name in 'Builder','Controller','Immersive','Taskman','Provider','Hooks','SettingsKey','SettingsActivation',
                          'SettingsUri','DesktopManager','DesktopAction') {
            $values[$name] = '0x{0:X8}' -f [ShellProbe]::Value($name)
        }
        foreach ($name in 'SettingsPid','DesktopKeys','DesktopCount','DesktopKey','AltReady','TrackerFront',
                          'AltSession','AltOrigin','AltChoice','BringWindow','BringResult') {
            $values[$name] = [ShellProbe]::Value($name)
        }
        $row = [ordered]@{
            stage=$Stage; shell=[ShellProbe]::Shell(); tray=[ShellProbe]::Tray()
            front=[ShellProbe]::Describe([ShellProbe]::GetForegroundWindow())
            status=$values
        }
        if ($List) {
            $row.windows = [ShellProbe]::Windows()
            $row.settingsProcesses = @(Get-Process -Name SystemSettings -ErrorAction Ignore |
                Where-Object SessionId -eq $session | Select-Object -ExpandProperty Id)
        }
        Write-Host ($row | ConvertTo-Json -Depth 6 -Compress)
    }
}
function Test-Feature($Data, [string]$Feature, [scriptblock]$Measure) {
    $Data[$Feature] = $false
    Invoke-Check "$($Data.phase) $Feature" {
        $Data[$Feature] = (& $Measure) -eq $true
        if (!$Data[$Feature]) { throw 'Expected a positive result.' }
    }
}
function Test-Owner([string]$Name, [switch]$DesktopOnly) {
    $number = [ShellProbe]::Shell()
    if (!$number -or (!$DesktopOnly -and [ShellProbe]::Tray() -ne $number)) { return $false }
    $current = Get-Process -Id $number -ErrorAction Ignore
    $path = if ($Name -eq 'tsuta-win') { $exe } else { $explorer }
    return $current -and $current.SessionId -eq $session -and $current.Path -eq $path
}
function Get-SettingsWindow {
    foreach ($item in @(Get-Process -Name SystemSettings -ErrorAction Ignore)) {
        if ($item.SessionId -eq $session -and [ShellProbe]::AppWindow($item.Id) -ne [IntPtr]::Zero) { return $item }
    }
}
function Close-TestApp($App, [string]$Kind, $Data) {
    if (!$App -or $App.HasExited) { return }
    # Hold the process handle across the identity check, WM_CLOSE and wait.
    # Never terminate ApplicationFrameHost, a process tree or a name match.
    [void]$App.Handle
    $expected = if ($Kind -eq 'settings') {
        $App.Id -eq $Data.settingsPid -and $App.Path -eq (Join-Path $env:windir 'ImmersiveControlPanel\SystemSettings.exe')
    } else {
        $App.Id -eq $Data.activation -and $App.Path -like '*\Microsoft.WindowsStore_*__8wekyb3d8bbwe\*.exe'
    }
    if (!$expected -or $App.SessionId -ne $session) { throw 'Not a fixture app in this session.' }
    $frame = [ShellProbe]::AppWindow($App.Id)
    $owner = [ShellProbe]::Owner($frame)
    $posted = $false
    if ($owner -eq $App.Id -or ($owner -and (Get-Process -Id $owner -ErrorAction Ignore).ProcessName -eq 'ApplicationFrameHost')) {
        $posted = [ShellProbe]::CloseFrame($App.Id, $frame)
    }
    $outcome = [ordered]@{ pid=$App.Id; framePid=$owner; posted=$posted; forced=$false; exited=$false }
    $Data["$($Kind)Close"] = $outcome
    # Closing a packaged app may only hide or suspend it. Require process
    # exit even when the window has gone, so the next activation is cold.
    if (!$App.WaitForExit(5000)) {
        $outcome.forced = $true
        try { $App.Kill() } catch { if (!$App.HasExited) { throw } }
    }
    $outcome.exited = $App.WaitForExit(5000)
    if (!$outcome.exited -or [ShellProbe]::AppWindow($App.Id) -ne [IntPtr]::Zero) {
        throw "App $($App.Id) did not exit."
    }
}
function Wait-Settings($Data) {
    return Wait-Probe {
        $found = Get-SettingsWindow
        if (!$found) { return $false }
        $Data.settingsPid = $found.Id
        return $true
    } 8
}
function Test-Settings($Data) {
    # A successful shortcut must never stand in for another program using
    # the protocol. Require a cold launch and close between the two attempts.
    $routes = if ($Data.phase -eq 'live') { 'settingsShortcut','settings' } else { 'settings' }
    foreach ($route in $routes) {
        $attempt = @{}
        $label = "$($Data.phase) $route"
        Test-Feature $Data $route {
            if (Get-SettingsWindow) { throw 'Settings already visible. Cannot credit a fresh launch.' }
            try {
                if ($route -eq 'settingsShortcut') {
                    [ShellProbe]::Chord(0x5b,0x49)
                } else {
                    $Data.settingsDispatch = Receive-Probe ([ShellProbe]::Settings())
                    if ($Data.settingsDispatch -ne 'dispatched') { throw $Data.settingsDispatch }
                }
                Wait-Settings $attempt
            } finally { Show-Probe $label -List }
        }
        Invoke-Check "$label close" {
            if ($attempt.settingsPid) {
                $Data["$($route)Pid"] = $attempt.settingsPid
                $app = Get-Process -Id $attempt.settingsPid -ErrorAction Ignore
                try { Close-TestApp $app 'settings' $attempt }
                finally {
                    $Data["$($route)Close"] = $attempt.settingsClose
                    if ($app) { $app.Dispose() }
                }
            }
            if (Get-SettingsWindow) { throw 'Settings remained visible.' }
        }
    }
}
function Test-Store($Data) {
    $Data.store = $false
    if (!(Test-Path 'Registry::HKEY_CLASSES_ROOT\ms-windows-store')) {
        $Data.store = 'unavailable'
        $Data.storeReason = 'No HKCR\ms-windows-store handler'
        return
    }
    $Data.activation = Receive-Probe ([ShellProbe]::Activate('Microsoft.WindowsStore_8wekyb3d8bbwe!App'))
    if ($Data.activation -le 0) { throw "Store activation returned $($Data.activation)." }
    $app = Get-Process -Id $Data.activation
    try {
        Test-Feature $Data 'store' {
            Wait-Probe { !$app.HasExited -and [ShellProbe]::AppWindow($app.Id) -ne [IntPtr]::Zero } 8
        }
    } finally { Close-TestApp $app 'store' $Data }
}
function Get-Toast {
    # Get-StartApps and the WinRT projection are provided by Windows PowerShell.
    $start = [Diagnostics.ProcessStartInfo]::new((Join-Path $env:windir 'System32\WindowsPowerShell\v1.0\powershell.exe'))
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.RedirectStandardOutput = $true
    foreach ($arg in '-NoProfile','-NonInteractive','-STA','-File',(Join-Path $PSScriptRoot 'shell-toast.ps1')) {
        $start.ArgumentList.Add($arg)
    }
    $worker = [Diagnostics.Process]::Start($start)
    try {
        $text = $worker.StandardOutput.ReadToEndAsync()
        if (!$worker.WaitForExit(30000)) {
            $worker.Kill()
            throw 'The toast probe timed out.'
        }
        if ($worker.ExitCode -or !$text.Wait(5000)) { throw 'No toast result.' }
        return $text.Result | ConvertFrom-Json
    } finally { $worker.Dispose() }
}
function Set-ProbeFocus($Window) {
    $Window.Activate()
    return Wait-Probe { [ShellProbe]::GetForegroundWindow() -eq $Window.Handle } 3
}
function Test-Switch($Data, [string]$Name, $From, $To) {
    $stage = "$($Data.phase) $Name"
    Test-Feature $Data $Name {
        $move = [ordered]@{ from=$From.Handle.ToInt64(); to=$To.Handle.ToInt64() }
        $Data["$($Name)Move"] = $move
        try {
            if (!(Set-ProbeFocus $From)) { throw "No focus on $($From.Text)." }
            $move.before = [ShellProbe]::GetForegroundWindow().ToInt64()
            $move.session = [ShellProbe]::Value('AltSession')
            # Both target windows live on this STA. Keep it handling foreground
            # notifications while the keyboard chord is held on another thread.
            [void](Receive-Probe ([ShellProbe]::Switch()))
            Wait-Probe { [ShellProbe]::GetForegroundWindow() -eq $To.Handle } 3
        } finally {
            $move.after = [ShellProbe]::GetForegroundWindow().ToInt64()
            Show-Probe $stage -List
        }
    }
}
function Get-DesktopOrder {
    # These are the same two locations used by the bar's desktop strip.
    $root = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer'
    $key = Join-Path $root 'VirtualDesktops'
    $ids = Get-ItemPropertyValue -LiteralPath $key -Name VirtualDesktopIDs -ErrorAction Ignore
    $here = Get-ItemPropertyValue -LiteralPath $key -Name CurrentVirtualDesktop -ErrorAction Ignore
    if (!$here) {
        $sessionKey = Join-Path $root "SessionInfo\$session\VirtualDesktops"
        $here = Get-ItemPropertyValue -LiteralPath $sessionKey -Name CurrentVirtualDesktop -ErrorAction Ignore
    }
    $order = @(
        for ($i=0; $i+16 -le $ids.Length; $i+=16) {
            [guid]::new([byte[]]$ids[$i..($i+15)])
        }
    )
    $current = if ($here.Length -eq 16) { [guid]::new([byte[]]$here) } elseif ($order.Count -eq 1) { $order[0] }
    [pscustomobject]@{ order=$order; current=$current }
}
function Test-DesktopCycle($Data, $Window) {
    $start = Get-DesktopOrder
    if (!$start.order.Count -and $Data.membership.success) {
        # A first sign-in may not write the array until a second desktop exists.
        $start = [pscustomobject]@{ order=@($Data.membership.id); current=$Data.membership.id }
    }
    $cycle = [ordered]@{ start=$start }
    $Data.desktops = $cycle
    $phase = $Data.phase
    $owner = $Data.shell
    try {
        Test-Feature $Data 'virtualAdd' {
            if (!$start.current -or $start.current -notin $start.order) { throw 'Cannot identify the original desktop.' }
            if ($owner -ne [ShellProbe]::Shell() -or !(Set-ProbeFocus $Window)) { throw 'Test window is not in front.' }
            [ShellProbe]::DesktopKey(0x44)
            $changed = Wait-Probe {
                $cycle.add = Get-DesktopOrder
                $new = @($cycle.add.order | Where-Object { $_ -notin $start.order })
                if ($new.Count -ne 1 -or $cycle.add.order.Count -ne $start.order.Count+1) { return $false }
                $cycle.created = $new[0]
                return $cycle.add.current -eq $cycle.created
            } 5
            if (!$changed) { throw 'Win+Ctrl+D did not select a new desktop.' }
            $cycle.away = Receive-Probe ([ShellProbe]::Virtual($Window.Handle))
            $cycle.away.currentHr -eq '0x00000000' -and !$cycle.away.current -and $cycle.away.id -eq $start.current
        }
        Show-Probe "$phase new desktop"
        if (!$cycle.created) { return }
        $index = [array]::IndexOf($cycle.add.order, $cycle.created)
        Test-Feature $Data 'virtualLeft' {
            if ($index -lt 1 -or $cycle.add.current -ne $cycle.created) { throw 'No new desktop to switch from.' }
            [ShellProbe]::DesktopKey(0x25)
            Wait-Probe {
                $cycle.left = Get-DesktopOrder
                $cycle.left.current -eq $cycle.add.order[$index-1]
            } 5
        }
        Show-Probe "$phase left desktop"
        Test-Feature $Data 'virtualRight' {
            if (!$Data.virtualLeft) { throw 'Left-hand desktop was not selected.' }
            [ShellProbe]::DesktopKey(0x27)
            Wait-Probe {
                $cycle.right = Get-DesktopOrder
                $cycle.right.current -eq $cycle.created
            } 5
        }
        Show-Probe "$phase right desktop"
    } finally {
        if ($cycle.created) {
            Test-Feature $Data 'virtualClose' {
                $now = Get-DesktopOrder
                if ($owner -ne [ShellProbe]::Shell() -or $cycle.created -in $start.order -or
                    $now.current -ne $cycle.created -or $cycle.created -notin $now.order) {
                    throw 'Refusing to close any desktop other than the new test desktop.'
                }
                [ShellProbe]::DesktopKey(0x73)
                $closed = Wait-Probe {
                    $cycle.end = Get-DesktopOrder
                    ($cycle.end.order -join ',') -eq ($start.order -join ',') -and $cycle.end.current -in $start.order
                } 5
                if (!$closed) { throw 'The original desktops did not return.' }
                $from = [array]::IndexOf($start.order, $cycle.end.current)
                $to = [array]::IndexOf($start.order, $start.current)
                while ($from -ne $to) {
                    $next = $from + [math]::Sign($to-$from)
                    $key = if ($next -lt $from) { 0x25 } else { 0x27 }
                    [ShellProbe]::DesktopKey($key)
                    if (!(Wait-Probe { (Get-DesktopOrder).current -eq $start.order[$next] } 5)) { throw 'Cannot return to original desktop.' }
                    $from = $next
                }
                $cycle.returned = Receive-Probe ([ShellProbe]::Virtual($Window.Handle))
                $cycle.returned.success -and $cycle.returned.id -eq $start.current
            }
            Show-Probe "$phase closed desktop"
        }
    }
}
function Test-Input($Data) {
    $first = [System.Windows.Forms.Form]::new()
    $second = [System.Windows.Forms.Form]::new()
    $entry = [System.Windows.Forms.TextBox]::new()
    try {
        $first.Text = 'Shell probe A'
        $second.Text = 'Shell probe B'
        $second.Controls.Add($entry)
        # The two windows otherwise have the same app ID, so Alt+Tab can
        # legitimately skip one in grouped mode.
        Invoke-Check "$($Data.phase) app IDs" {
            [ShellProbe]::Group($first.Handle,'Tsuta.Shell.Probe.A')
            [ShellProbe]::Group($second.Handle,'Tsuta.Shell.Probe.B')
        }
        if ($Data.phase -eq 'live') {
            Test-Feature $Data 'client' { Receive-Probe ([ShellProbe]::BarClient($first.Handle)) }
            Test-Feature $Data 'trayClient' { Receive-Probe ([ShellProbe]::TrayClient($first.Handle)) }
        }
        $first.Show()
        $focused = Set-ProbeFocus $first
        $second.Show()
        Test-Feature $Data 'focus' { (Set-ProbeFocus $second) -and $entry.Focus() -and $focused }
        Test-Feature $Data 'virtual' {
            try {
                $Data.firstMembership = Receive-Probe ([ShellProbe]::Virtual($second.Handle))
                $Data.membership = $Data.firstMembership
                if ($Data.membership.success) { return $true }
                Wait-Probe {
                    $Data.membership = Receive-Probe ([ShellProbe]::Virtual($second.Handle))
                    $Data.membership.success
                } 3
            } finally { Show-Probe "$($Data.phase) virtual" -List }
        }
        Test-Feature $Data 'ime' { [ShellProbe]::Ime($entry.Handle) }
        # Re-establish focus after each failure, never type into another app.
        Test-Switch $Data 'altTab' $second $first
        Test-Switch $Data 'altTabBack' $first $second
        if ($Data.phase -eq 'live') {
            Test-Feature $Data 'clipboardPanel' {
                if (!(Set-ProbeFocus $second) -or !$entry.Focus()) { throw 'No focus on the test field.' }
                foreach ($sample in 'first shell sample','second shell sample') {
                    [System.Windows.Forms.Clipboard]::SetText($sample)
                    Start-Sleep -Milliseconds 300
                    [System.Windows.Forms.Application]::DoEvents()
                }
                [ShellProbe]::Chord(0x5b,0x56)
                Wait-Probe {
                    [ShellProbe]::Front() -eq $Data.shell -and [ShellProbe]::GetForegroundWindow() -ne [ShellProbe]::GetShellWindow()
                } 4
            }
            Test-Feature $Data 'clipboardRecall' {
                if (!$Data.clipboardPanel -or [ShellProbe]::Front() -ne $Data.shell) { throw 'No clipboard panel.' }
                [System.Windows.Forms.SendKeys]::SendWait('{HOME}{DOWN}{ENTER}')
                Wait-Probe { $entry.Text -eq 'first shell sample' } 4
            }
            if ($Data.clipboardPanel -and [ShellProbe]::Front() -eq $Data.shell) {
                [System.Windows.Forms.SendKeys]::SendWait('{ESC}')
            }
        }
        Invoke-Check "$($Data.phase) desktop cycle" { Test-DesktopCycle $Data $second }
    } finally {
        foreach ($form in $first,$second) {
            if ($form.IsHandleCreated) {
                try { [ShellProbe]::Group($form.Handle,'') } catch { Write-Warning 'Could not clear the test window app ID.' }
            }
            $form.Dispose()
        }
    }
}
function Test-Session($Data) {
    $phase = $Data.phase
    $Data.shell = [ShellProbe]::Shell()
    $Data.tray = [ShellProbe]::Tray()
    $Data.layouts = [ShellProbe]::Layouts()
    $Data.windowsSnap = [ShellProbe]::WindowsSnap()
    $Data.icons = [ShellProbe]::Icons()
    Invoke-Check "$phase notifications" { $Data.notificationState = Receive-Probe ([ShellProbe]::Notifications()) }
    Invoke-Check "$phase appbar" {
        $Data.bar = Receive-Probe ([ShellProbe]::Reserved())
        # This checks for Tsuta's top edge. Explorer normally uses the bottom.
        if ($phase -eq 'live' -and !$Data.bar) { throw 'No top appbar reservation.' }
    }
    if ($phase -eq 'live') {
        Invoke-Check 'immersive result' {
            [void](Wait-Probe { [ShellProbe]::Immersive() -ne 0 } 8)
            $Data.immersive = '0x{0:X8}' -f [ShellProbe]::Immersive()
            Show-Probe 'controller startup'
            if ([ShellProbe]::Immersive() -ne 1) { throw "Start returned $($Data.immersive)" }
        }
        foreach ($name in 'ShellReadyEvent','ShellStartupEvent') {
            Test-Feature $Data $name {
                $signal = [Threading.EventWaitHandle]::OpenExisting("Local\$name")
                try { $signal.WaitOne(0) } finally { $signal.Dispose() }
            }
        }
    }
    Invoke-Check "$phase Settings activation and close" { Test-Settings $Data }
    Invoke-Check "$phase Store activation and close" { Test-Store $Data }
    Invoke-Check "$phase toast" {
        $Data.toast = Get-Toast
        foreach ($name in 'submitted','history') {
            if ($Data.toast.$name -ne $true) { Add-Failure "$phase toast $name" 'See the toast record.' }
        }
    }
    Invoke-Check "$phase input" { Test-Input $Data }
    Write-Host ($Data | ConvertTo-Json -Depth 7 -Compress)
}
function Show-Shell([string]$Stage) {
    Write-Host "[$Stage] shell=$([ShellProbe]::Shell()) tray=$([ShellProbe]::Tray()) icons=$([ShellProbe]::Icons()) snap=$([ShellProbe]::WindowsSnap())"
}
function Enter-Shell([string]$Stage) {
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.UseShellExecute = $false
    $start.Environment['TSUTA_SHELL_PROBE'] = '1'
    $start.ArgumentList.Add('--shell-live')
    $child = [Diagnostics.Process]::Start($start)
    try {
        $ready = Wait-Probe { (Test-Owner 'tsuta-win') -and [ShellProbe]::Icons() } 45
        Show-Shell $Stage
        if (!$ready) { throw "No complete replacement desktop and tray. Started PID=$($child.Id), exit=$($child.ExitCode)" }
        if ($child.Id -ne [ShellProbe]::Shell()) { throw "The initial process $($child.Id) did not keep the desktop." }
    } finally { $child.Dispose() }
}
function Invoke-ShellCommand([string]$Argument) {
    $child = Start-Process -FilePath $exe -ArgumentList $Argument -PassThru
    try {
        if (!$child.WaitForExit(45000)) { throw "$Argument timed out." }
        Write-Host "$Argument exit=$($child.ExitCode)"
        if ($child.ExitCode) { throw "$Argument failed." }
    } finally { $child.Dispose() }
}
function Test-Crash([int]$Round) {
    $old = [ShellProbe]::Shell()
    if (!$old) { throw 'No replacement desktop to end.' }
    $owned = Get-Process -Id $old
    try {
        [void]$owned.Handle
        if ($owned.SessionId -ne $session -or $owned.Path -ne $exe -or [ShellProbe]::Shell() -ne $old) {
            throw 'No test-owned shell. Refusing to end an unrelated process.'
        }
        $owned.Kill()
        $next = if ($Round -eq 1) { 'tsuta-win' } else { 'explorer' }
        $ok = Wait-Probe { [ShellProbe]::Shell() -ne $old -and (Test-Owner $next) } 40
        Show-Shell "crash $Round from $old"
        if (!$ok) { throw "Expected $next to own the desktop and tray." }
    } finally { $owned.Dispose() }
}
function Test-RunnerActive {
    return [bool](Get-Process -Name tsuta-win -ErrorAction Ignore |
        Where-Object { $_.SessionId -eq $session -and $_.Path -eq $exe })
}
function Restore-Explorer {
    # Each step gets a chance even after a failed or timed-out leave request.
    Invoke-Check 'cleanup leave' {
        if (Test-Owner 'tsuta-win' -DesktopOnly) { Invoke-ShellCommand '--leave-shell' }
    }
    Invoke-Check 'cleanup quit' {
        if (Test-RunnerActive) { Invoke-ShellCommand '--quit' }
    }
    Invoke-Check 'cleanup Explorer' {
        if (![ShellProbe]::Shell() -and !(Wait-Probe { [ShellProbe]::Shell() } 3)) {
            Write-Host 'Starting Explorer on the unclaimed desktop.'
            Start-Process -FilePath $explorer
        }
        $restored = Wait-Probe { Test-Owner 'explorer' }
        Show-Shell 'restored'
        if (!$restored) { throw 'Explorer did not recover both desktop and tray.' }
    }
    Invoke-Check 'cleanup processes' {
        if (!(Wait-Probe { !(Test-RunnerActive) } 10)) { throw 'A test process is still running.' }
    }
}
$session = (Get-Process -Id $PID).SessionId
if (![Environment]::UserInteractive -or $session -eq 0) {
    throw 'No interactive desktop. Shell switch, input, Store, Settings and recovery remain untested.'
}
Add-Type -AssemblyName System.Windows.Forms
$explorer = Join-Path $env:windir 'explorer.exe'
if ([ShellProbe]::Shell() -and !(Test-Owner 'explorer')) { throw 'The current desktop is not Explorer.' }

$before = [ordered]@{ phase='before' }
$live = [ordered]@{ phase='live' }
try {
    Invoke-Check 'baseline' { Test-Session $before }
    Invoke-Check 'first switch' { Enter-Shell 'first switch' }
    if (!(Test-Owner 'tsuta-win' -DesktopOnly)) {
        # A failed startup can leave an ordinary bar. Reset, then give the
        # remaining tests an independent chance without losing the failure.
        Restore-Explorer
        Invoke-Check 'switch retry' { Enter-Shell 'switch retry' }
    }
    Invoke-Check 'live' {
        if (!(Test-Owner 'tsuta-win' -DesktopOnly)) {
            $live.blocked = 'No Tsuta desktop for appbar, tray, startup, app activation, toast and input checks.'
            Write-Host ($live | ConvertTo-Json -Compress)
            throw $live.blocked
        }
        Test-Session $live
        if ($before.store -eq $true -and $live.store -ne $true) { throw 'Lost Store activation.' }
    }
    Invoke-Check 'ownership after activation' {
        Show-Shell 'after activation'
        if (!(Test-Owner 'tsuta-win') -or [ShellProbe]::Shell() -ne $live.shell) { throw 'Shell changed during the live probes.' }
    }
    foreach ($round in 1..2) { Invoke-Check "crash $round" { Test-Crash $round } }
    Invoke-Check 'Windows snap after recovery' {
        $snap = [ShellProbe]::WindowsSnap()
        Write-Host "[snap recovery] before=$($before.windowsSnap) after=$snap"
        if ($before.windowsSnap -ge 0 -and $snap -ne $before.windowsSnap) { throw "Expected $($before.windowsSnap), got $snap." }
    }
    if (!(Test-Owner 'explorer')) {
        Add-Failure 'automatic recovery' 'Restoring Explorer before a separate live return test.'
        Restore-Explorer
    }
    Invoke-Check 'second switch' { Enter-Shell 'second switch' }
    Invoke-Check 'live return' {
        if (!(Test-Owner 'tsuta-win' -DesktopOnly)) { throw 'No Tsuta desktop to leave.' }
        Invoke-ShellCommand '--leave-shell'
        if (!(Wait-Probe { Test-Owner 'explorer' })) { throw 'Explorer did not resume desktop and tray ownership.' }
        Show-Shell 'live return'
    }
} catch {
    Add-Failure 'supervisor' "$($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))"
} finally {
    Restore-Explorer
}
Write-Host (@{phase='summary'; failures=$failures} | ConvertTo-Json -Compress)
if ($failures.Count) { throw ('Shell checks failed for ' + ($failures -join ', ')) }
