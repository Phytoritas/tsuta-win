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
    public static int[] TrayOwners() {
        // The relay and Explorer can trade z-order while a full-screen snip opens.
        // A FindWindowEx cursor can then skip or repeat a tray. Enumerate both
        // hidden and visible windows together and keep duplicate owners detectable.
        const string tray="Shell_TrayWnd";
        var owners=new System.Collections.Generic.List<int>();
        var name=new System.Text.StringBuilder(256);
        if (!EnumWindows(delegate(IntPtr hwnd, IntPtr unused) {
            if (GetClassName(hwnd,name,name.Capacity)==tray.Length &&
                String.Equals(name.ToString(),tray,StringComparison.OrdinalIgnoreCase))
                owners.Add(Owner(hwnd));
            return true;
        },IntPtr.Zero)) return Array.Empty<int>();
        return owners.ToArray();
    }
    public static uint Value(string name) {return unchecked((uint)GetProp(GetShellWindow(),"Tsuta.Win."+name).ToInt64());}
    public static IntPtr SinglePanel(int pid, string cls, string marker) {
        var hwnd=IntPtr.Zero;
        var found=IntPtr.Zero;
        while ((hwnd=FindWindowEx(IntPtr.Zero,hwnd,cls,null))!=IntPtr.Zero) {
            if (!IsWindowVisible(hwnd) || (marker!=null && GetProp(hwnd,marker).ToInt64()!=1)) continue;
            if (Owner(hwnd)!=pid || found!=IntPtr.Zero)
                throw new InvalidOperationException("Unexpected owner or duplicate "+cls+" panel.");
            found=hwnd;
        }
        return found;
    }
    public static IntPtr SettingsHub(int pid) => SinglePanel(pid,"TsutaWin","Tsuta.Win.SettingsHub");
    public static bool Display(IntPtr hub) => GetProp(hub,"Tsuta.Win.SettingsDisplay").ToInt64()==1;
    public static bool Software(IntPtr hub) => GetProp(hub,"Tsuta.Win.SettingsSoftware").ToInt64()==1;
    public static IntPtr Capture(int pid) => SinglePanel(pid,"Tsuta.Win.Capture",null);
    public static bool SettingsReceiver(int pid) {
        var hwnd=IntPtr.Zero;
        while ((hwnd=FindWindowEx(IntPtr.Zero,hwnd,"Tsuta Shell Listener",null))!=IntPtr.Zero) {
            if (Owner(hwnd)==pid && GetProp(hwnd,"Tsuta.Win.SettingsReceiver").ToInt64()==1) return true;
        }
        return false;
    }
    public static bool Escape(IntPtr window, int pid) => PanelKey(window,pid,0x1b);
    public static bool PanelKey(IntPtr window, int pid, byte key) {
        if (window==IntPtr.Zero || Owner(window)!=pid || window!=GetForegroundWindow()) return false;
        keybd_event(key,0,0,UIntPtr.Zero);
        keybd_event(key,0,2,UIntPtr.Zero);
        return true;
    }
    public static bool VisibleFrame(IntPtr hwnd, int owner) {
        int cloak;
        return Owner(hwnd)==owner && IsWindowVisible(hwnd) &&
               (DwmGetWindowAttribute(hwnd,14,out cloak,4)<0 || cloak==0);
    }
    public static IntPtr SettingsDialog(int stage, int pid) {
        var found=IntPtr.Zero;
        EnumWindows(delegate(IntPtr hwnd, IntPtr unused) {
            if (IsWindowVisible(hwnd) && GetProp(hwnd,"Tsuta.Win.SettingsStage").ToInt64()==stage &&
                (pid==0 || Owner(hwnd)==pid)) found=hwnd;
            return found==IntPtr.Zero;
        },IntPtr.Zero);
        return found;
    }
    public static bool Choose(IntPtr hwnd, int pid, int stage, int button) {
        if (pid<=0 || hwnd==IntPtr.Zero || hwnd!=SettingsDialog(stage,pid)) return false;
        // TDM_CLICK_BUTTON sends a command to this dialog only.
        return PostMessageW(hwnd,0x400+102,(IntPtr)button,IntPtr.Zero);
    }
    [StructLayout(LayoutKind.Sequential)] struct Copy {
        public IntPtr tag;
        public int size;
        public IntPtr bytes;
    }
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeoutW(IntPtr hwnd, uint message,
        IntPtr from, ref Copy data, int flags, int timeout, out IntPtr result);
    // Send the same tagged URI as the tools, from a different process.
    public static bool SettingsLink(int shell, string uri) {
        var hwnd=GetShellWindow();
        if (shell==0 || Owner(hwnd)!=shell) return false;
        var bytes=System.Text.Encoding.UTF8.GetBytes(uri);
        var copy=new Copy {tag=(IntPtr)BitConverter.ToUInt32(System.Text.Encoding.ASCII.GetBytes("TsWS"),0),
            size=bytes.Length, bytes=Marshal.AllocHGlobal(bytes.Length)};
        try {
            Marshal.Copy(bytes,0,copy.bytes,bytes.Length);
            IntPtr result;
            return SendMessageTimeoutW(hwnd,0x4A,IntPtr.Zero,ref copy,0x23,5000,out result)!=IntPtr.Zero &&
                   result==(IntPtr)1;
        } finally { Marshal.FreeHGlobal(copy.bytes); }
    }
    public static bool ClosePanel(IntPtr hwnd, int pid) {
        return pid>0 && Owner(hwnd)==pid && PostMessageW(hwnd,0x10,IntPtr.Zero,IntPtr.Zero);
    }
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
    public static void Chord(byte modifier, byte key, int hold = 120) {
        keybd_event(modifier,0,0,UIntPtr.Zero);
        System.Threading.Thread.Sleep(100);
        keybd_event(key,0,0,UIntPtr.Zero);
        keybd_event(key,0,2,UIntPtr.Zero);
        System.Threading.Thread.Sleep(hold);
        keybd_event(modifier,0,2,UIntPtr.Zero);
    }
    public static Task<bool> Switch(bool explorer) => Task.Run(() => {
        // Explorer initializes its XAML switcher on the first invocation.
        // Let it receive Alt-up after opening. Keep Tsuta's quick chord.
        Chord(0x12,0x09,explorer ? 650 : 120);
        return true;
    });
    public static void DesktopKey(byte key) => WindowsKey(0xa2,key);
    static void WindowsKey(byte modifier, byte key) {
        uint ext = key==0x25 || key==0x27 ? 1u : 0u;
        keybd_event(0x5b,0,1,UIntPtr.Zero);
        keybd_event(modifier,0,0,UIntPtr.Zero);
        keybd_event(key,0,ext,UIntPtr.Zero);
        keybd_event(key,0,ext|2,UIntPtr.Zero);
        keybd_event(modifier,0,2,UIntPtr.Zero);
        keybd_event(0x5b,0,3,UIntPtr.Zero);
    }
    public static void SnipKey(bool printScreen) {
        if (!printScreen) { WindowsKey(0xa0,0x53); return; }
        keybd_event(0x2c,0x37,1,UIntPtr.Zero);
        keybd_event(0x2c,0x37,3,UIntPtr.Zero);
    }
    [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();
    [DllImport("user32.dll")] public static extern bool IsClipboardFormatAvailable(uint format);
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
$script:activeProbe = $null
function Assert-ShellOwner {
    $probe = $script:activeProbe
    if (!$probe) { return }
    if ($probe.lost) { throw $probe.lost }
    $shell = [ShellProbe]::Shell()
    if ($probe.explorer) {
        # --replace-bar hides Explorer's tray and adds a Shell_TrayWnd relay.
        # Either can be first. Once the relay appears, neither may disappear.
        $expected = $probe.explorer
        $tray = [ShellProbe]::TrayOwners()
        $validTray = $tray.Count -eq 1 -and $tray[0] -eq $expected -and !$probe.data.relay
        if ($tray.Count -eq 2 -and $tray -contains $expected -and $tray -contains $probe.process.Id) {
            $probe.data.relay = $probe.process.Id
            $validTray = $true
        }
    } else {
        $expected = $probe.process.Id
        $tray = [ShellProbe]::Tray()
        $validTray = $tray -eq $expected
    }
    if ($expected -eq $shell -and $validTray -and !$probe.process.HasExited) { return }
    $probe.lost = "Lost PID $($probe.process.Id) or desktop $expected during $($probe.stage), now shell=$shell tray=$tray."
    $probe.data.lost = $probe.lost
    $probe.data.lostAt = [DateTime]::UtcNow.ToString('o')
    Write-Warning $probe.lost
    throw $probe.lost
}
function Wait-Probe([scriptblock]$Ready, [int]$Seconds=20, [int]$IntervalMs=100) {
    $until = [DateTime]::UtcNow.AddSeconds($Seconds)
    do {
        [System.Windows.Forms.Application]::DoEvents()
        Assert-ShellOwner
        $done = & $Ready
        Assert-ShellOwner
        if ($done) { return $true }
        Start-Sleep -Milliseconds $IntervalMs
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
    $scope = $script:activeProbe
    if ($scope) { $outer = $scope.stage; $scope.stage = $Label }
    try {
        Assert-ShellOwner
        & $Check
        Assert-ShellOwner
    } catch {
        if ($scope.lost) { throw }
        Add-Failure $Label "$($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))"
    } finally {
        if ($scope) { $scope.stage = $outer }
    }
}
function Receive-Probe($Work) {
    if (!(Wait-Probe { $Work.IsCompleted } 15)) { throw 'Shell API timed out.' }
    return $Work.GetAwaiter().GetResult()
}
function Show-Probe([string]$Stage, [switch]$List) {
    Invoke-Check "$Stage diagnostics" {
        $values = [ordered]@{}
        foreach ($name in 'Ready','SettingsKey') {
            $values[$name] = '0x{0:X8}' -f [ShellProbe]::Value($name)
        }
        foreach ($name in 'BarPainted','AltReady','TrackerFront',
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
        $passed = (& $Measure) -eq $true
        Assert-ShellOwner
        $Data[$Feature] = $passed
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
    if (!(Wait-Probe { $App.HasExited } 5)) {
        $outcome.forced = $true
        try { $App.Kill() } catch { if (!$App.HasExited) { throw } }
    }
    $outcome.exited = $App.WaitForExit(5000)
    if (!$outcome.exited -or [ShellProbe]::AppWindow($App.Id) -ne [IntPtr]::Zero) {
        throw "App $($App.Id) did not exit."
    }
}
function Wait-Settings($Data, [int]$Seconds=8) {
    return Wait-Probe {
        $found = Get-SettingsWindow
        if (!$found) { return $false }
        $Data.settingsPid = $found.Id
        return $true
    } $Seconds
}
function Close-Settings($Data) {
    Invoke-Check "$($Data.phase) Settings close" {
        if ($Data.settingsPid) {
            $app = Get-Process -Id $Data.settingsPid -ErrorAction Ignore
            try { Close-TestApp $app 'settings' $Data }
            finally { if ($app) { $app.Dispose() } }
        }
        if (Get-SettingsWindow) { throw 'Settings remained visible.' }
    }
}
function Test-Settings($Data) {
    Test-Feature $Data 'settings' {
        if (Get-SettingsWindow) { throw 'Settings already visible. Cannot credit a fresh launch.' }
        try {
            $Data.settingsDispatch = Receive-Probe ([ShellProbe]::Settings())
            if ($Data.settingsDispatch -ne 'dispatched') { throw $Data.settingsDispatch }
            Wait-Settings $Data
        } finally { Show-Probe "$($Data.phase) settings" -List }
    }
    Close-Settings $Data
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
        if (!(Wait-Probe { $worker.HasExited } 30)) {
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
            [void](Receive-Probe ([ShellProbe]::Switch($Data.phase -eq 'before')))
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
    # Get-ItemPropertyValue throws even with -ErrorAction Ignore when a key
    # exists but the value has not yet been written on this first sign-in.
    $desktop = Get-Item -LiteralPath $key -ErrorAction Ignore
    $ids = $null
    $here = $null
    if ($desktop) {
        try {
            $ids = $desktop.GetValue('VirtualDesktopIDs')
            $here = $desktop.GetValue('CurrentVirtualDesktop')
        } finally { $desktop.Dispose() }
    }
    if (!$here) {
        $sessionKey = Join-Path $root "SessionInfo\$session\VirtualDesktops"
        $desktop = Get-Item -LiteralPath $sessionKey -ErrorAction Ignore
        if ($desktop) {
            try { $here = $desktop.GetValue('CurrentVirtualDesktop') }
            finally { $desktop.Dispose() }
        }
    }
    $order = @(
        for ($i=0; $i+16 -le $ids.Length; $i+=16) {
            [guid]::new([byte[]]$ids[$i..($i+15)]).ToString('D')
        }
    )
    $current = if ($here.Length -eq 16) { [guid]::new([byte[]]$here).ToString('D') } elseif ($order.Count -eq 1) { $order[0] }
    [pscustomobject]@{ order=$order; current=$current }
}
function Wait-DesktopPosition($Cycle, $Window, [string]$Step, [string]$Target) {
    # The registry can point to the destination while the foreground window
    # is still on the old desktop. Require membership and the registry order
    # to agree on two polls before sending the next shortcut.
    $state = @{ matched=$false }
    return Wait-Probe {
        $now = Get-DesktopOrder
        $Cycle[$Step] = $now
        $membership = Receive-Probe ([ShellProbe]::Virtual($Window.Handle))
        $Cycle["$($Step)Window"] = $membership
        $previous = $state.matched
        $state.matched = $now.current -eq $Target -and ($now.order -join ',') -eq ($Cycle.add.order -join ',') -and
            $membership.idHr -eq '0x00000000' -and $membership.id -eq $Cycle.start.current -and
            $membership.currentHr -eq '0x00000000' -and [bool]$membership.current -eq ($Target -eq $Cycle.start.current)
        $previous -and $state.matched
    } 5
}
function Test-DesktopCycle($Data, $Window) {
    $start = Get-DesktopOrder
    if (!$start.order.Count -and $Data.membership.success) {
        # A first sign-in may not write the array until a second desktop exists.
        $id = $Data.membership.id.ToString('D')
        $start = [pscustomobject]@{ order=@($id); current=$id }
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
            Wait-DesktopPosition $cycle $Window 'away' $cycle.created
        }
        Show-Probe "$phase new desktop"
        if (!$cycle.created) { return }
        $index = [array]::IndexOf($cycle.add.order, $cycle.created)
        Test-Feature $Data 'virtualLeft' {
            if (!$Data.virtualAdd -or $index -lt 1 -or $cycle.add.current -ne $cycle.created) { throw 'No new desktop to switch from.' }
            [ShellProbe]::DesktopKey(0x25)
            Wait-DesktopPosition $cycle $Window 'left' $cycle.add.order[$index-1]
        }
        Show-Probe "$phase left desktop"
        Test-Feature $Data 'virtualRight' {
            if (!$Data.virtualLeft) { throw 'Left-hand desktop was not selected.' }
            [ShellProbe]::DesktopKey(0x27)
            Wait-DesktopPosition $cycle $Window 'right' $cycle.created
        }
        Show-Probe "$phase right desktop"
    } finally {
        if ($cycle.created) {
            Test-Feature $Data 'virtualClose' {
                $settled = Wait-DesktopPosition $cycle $Window 'preClose' $cycle.created
                $now = Get-DesktopOrder
                $cycle.closing = $now
                $cycle.closingOwner = [ShellProbe]::Shell()
                $others = @($now.order | Where-Object { $_ -ne $cycle.created })
                if (!$settled -or $owner -ne $cycle.closingOwner -or $cycle.created -in $start.order -or
                    ($others -join ',') -ne ($start.order -join ',') -or ($now.order -join ',') -ne ($cycle.add.order -join ',') -or
                    $now.current -ne $cycle.created -or $cycle.created -notin $now.order) {
                    throw 'Refusing to close any desktop other than the new test desktop.'
                }
                [ShellProbe]::DesktopKey(0x73)
                $closed = Wait-Probe {
                    $cycle.end = Get-DesktopOrder
                    if (!$cycle.end.order.Count -and $start.order.Count -eq 1) {
                        $only = Receive-Probe ([ShellProbe]::Virtual($Window.Handle))
                        if ($only.success -and $only.id -eq $start.current) { $cycle.end = $start }
                    }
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
                Wait-Probe {
                    $cycle.returned = Receive-Probe ([ShellProbe]::Virtual($Window.Handle))
                    $cycle.returned.success -and $cycle.returned.id -eq $start.current
                } 3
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
        if ($Data.phase -ne 'before') {
            Test-Feature $Data 'client' { Receive-Probe ([ShellProbe]::BarClient($first.Handle)) }
            Test-Feature $Data 'trayClient' { Receive-Probe ([ShellProbe]::TrayClient($first.Handle)) }
        }
        $first.Show()
        $focused = Set-ProbeFocus $first
        $second.Show()
        Test-Feature $Data 'focus' { (Set-ProbeFocus $second) -and $entry.Focus() -and $focused }
        if ($Data.phase -eq 'before') {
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
        }
        Test-Feature $Data 'ime' { [ShellProbe]::Ime($entry.Handle) }
        # Re-establish focus after each failure, never type into another app.
        Test-Switch $Data 'altTab' $second $first
        Test-Switch $Data 'altTabBack' $first $second
        if ($Data.phase -ne 'before') {
            Test-Feature $Data 'clipboardPanel' {
                if (!(Set-ProbeFocus $second) -or !$entry.Focus()) { throw 'No focus on the test field.' }
                foreach ($sample in 'first shell sample','second shell sample') {
                    Assert-ShellOwner
                    [System.Windows.Forms.Clipboard]::SetText($sample)
                    Start-Sleep -Milliseconds 300
                    [System.Windows.Forms.Application]::DoEvents()
                }
                Assert-ShellOwner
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
        if ($Data.phase -eq 'before') {
            Invoke-Check "$($Data.phase) desktop cycle" { Test-DesktopCycle $Data $second }
        }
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
        if ($phase -ne 'before' -and !$Data.bar) { throw 'No top appbar reservation.' }
    }
    if ($phase -eq 'live') {
        Test-Feature $Data 'ready' { Wait-Probe { [ShellProbe]::Value('Ready') -eq 1 } 8 }
        Invoke-Check 'live desktop pixels' { Test-DesktopPixels $Data }
        $Data.virtual = 'unavailable without Explorer'
        $Data.store = 'not guaranteed without Explorer'
        foreach ($name in 'ShellReadyEvent','ShellStartupEvent') {
            Test-Feature $Data $name {
                $signal = [Threading.EventWaitHandle]::OpenExisting("Local\$name")
                try { $signal.WaitOne(0) } finally { $signal.Dispose() }
            }
        }
    } else {
        Invoke-Check "$phase Settings activation and close" { Test-Settings $Data }
        Invoke-Check "$phase Store activation and close" { Test-Store $Data }
    }
    Invoke-Check "$phase toast" {
        $Data.toast = Get-Toast
        foreach ($name in 'submitted','history') {
            if ($Data.toast.$name -ne $true) { Add-Failure "$phase toast $name" 'See the toast record.' }
        }
    }
    Invoke-Check "$phase input" { Test-Input $Data }
    if ($phase -eq 'live') { Invoke-Check "$phase capture" { Test-Capture $Data } }
}
function Show-Shell([string]$Stage) {
    Write-Host "[$Stage] shell=$([ShellProbe]::Shell()) tray=$([ShellProbe]::Tray()) icons=$([ShellProbe]::Icons()) snap=$([ShellProbe]::WindowsSnap())"
}
function New-ProbeStart([string]$Command, [string]$Uri) {
    $start = [Diagnostics.ProcessStartInfo]::new($exe)
    $start.UseShellExecute = $false
    $start.Environment['TSUTA_SHELL_PROBE'] = '1'
    $start.Environment['HOSTED_OUT'] = $outDirectory
    $start.ArgumentList.Add($Command)
    if ($Uri) { $start.ArgumentList.Add($Uri) }
    return $start
}
function Enter-Shell([string]$Stage, $Record) {
    # First observations since launching --shell-live, including Explorer handoff.
    # They are not Windows boot times. Tray and icons can appear in either order.
    $start = New-ProbeStart '--shell-live'
    $timing = [ordered]@{ desktopMs=$null; trayMs=$null; iconsMs=$null; readyMs=$null; barPaintedMs=$null }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $child = [Diagnostics.Process]::Start($start)
    try {
        $ready = Wait-Probe {
            if ($child.HasExited) { return $true }
            $desktop = [ShellProbe]::Shell() -eq $child.Id
            $tray = [ShellProbe]::Tray() -eq $child.Id
            $icons = $desktop -and [ShellProbe]::Icons()
            $marked = $desktop -and [ShellProbe]::Value('Ready') -eq 1
            $painted = $desktop -and [ShellProbe]::Value('BarPainted') -eq 1
            $ms = $clock.ElapsedMilliseconds
            if ($desktop -and $null -eq $timing.desktopMs) { $timing.desktopMs = $ms }
            if ($tray -and $null -eq $timing.trayMs) { $timing.trayMs = $ms }
            if ($icons -and $null -eq $timing.iconsMs) { $timing.iconsMs = $ms }
            if ($marked -and $null -eq $timing.readyMs) { $timing.readyMs = $ms }
            if ($painted -and $null -eq $timing.barPaintedMs) { $timing.barPaintedMs = $ms }
            $desktop -and $tray -and $icons -and $marked
        } 45 10
        # Paint can follow Ready. A covered display need not paint at all.
        if ($ready -and $null -eq $timing.barPaintedMs) {
            [void](Wait-Probe {
                if ($child.HasExited -or [ShellProbe]::Shell() -ne $child.Id) { return $true }
                if ([ShellProbe]::Value('BarPainted') -ne 1) { return $false }
                $timing.barPaintedMs = $clock.ElapsedMilliseconds
                return $true
            } 1 10)
        }
        if ($null -ne $Record) { $Record.launch = $timing }
        Write-Host (@{ phase='shellLiveLaunch'; stage=$Stage; pid=$child.Id; launch=$timing } | ConvertTo-Json -Compress)
        Show-Shell $Stage
        if ($child.HasExited) { throw ('PID {0} exited 0x{1:X8} during startup.' -f $child.Id,$child.ExitCode) }
        if (!$ready -or !(Test-Owner 'tsuta-win')) { throw "No complete replacement desktop and tray. Started PID=$($child.Id)." }
        if ($child.Id -ne [ShellProbe]::Shell()) { throw "The initial process $($child.Id) did not keep the desktop." }
        return $child
    } catch {
        if ($null -ne $Record) {
            $Record.lost = "$Stage - $($_.Exception.Message)"
            $Record.lostAt = [DateTime]::UtcNow.ToString('o')
            $Record.complete = $false
            $Record.started = $child.Id
            if ($child.HasExited) { $Record.exit = '0x{0:X8}' -f $child.ExitCode }
            Write-Host ($Record | ConvertTo-Json -Compress)
        }
        $child.Dispose()
        throw
    }
}
function Test-OwnedSession($Data) {
    $phase = $Data.phase
    $child = Enter-Shell "$phase switch" $Data
    $script:activeProbe = @{ process=$child; stage="$phase startup"; data=$Data }
    try {
        Assert-ShellOwner
        Test-Session $Data
        Assert-ShellOwner
        $Data.complete = $true
    } finally {
        $script:activeProbe = $null
        if ($Data.lost) {
            $Data.complete = $false
            if ($child.WaitForExit(5000)) { $Data.exit = '0x{0:X8}' -f $child.ExitCode }
            else { $Data.exit = 'process still running' }
            Show-Probe "$phase ownership lost" -List
        }
        $child.Dispose()
        Write-Host ($Data | ConvertTo-Json -Depth 7 -Compress)
    }
}
function Get-VisitPrompt([switch]$Mouse, [switch]$Unmapped) {
    Assert-ShellOwner
    if ([ShellProbe]::SettingsDialog(101,0) -ne [IntPtr]::Zero) { throw 'A Settings choice was already open.' }
    if ($Unmapped) {
        # Do not silently discard an unsupported query or launch it during this check.
        $expected = 0
        if (![ShellProbe]::SettingsLink($script:activeProbe.process.Id,'ms-settings:display?not-allowlisted')) {
            throw 'Unmapped Settings link rejected.'
        }
    } else {
        $uri = if ($Mouse) { 'ms-settings:mousetouchpad' } else { 'ms-settings:sound' }
        $attempt = [Diagnostics.Process]::Start((New-ProbeStart '--windows-settings' $uri))
        try { $expected = $attempt.Id } finally { $attempt.Dispose() }
    }
    if (!(Wait-Probe { [ShellProbe]::SettingsDialog(101,$expected) -ne [IntPtr]::Zero } 10)) {
        Show-Probe 'no Settings choice' -List
        throw 'Settings did not offer a choice.'
    }
    $handle = [ShellProbe]::SettingsDialog(101,$expected)
    $helper = Get-Process -Id ([ShellProbe]::Owner($handle))
    [void]$helper.Handle
    if ($helper.SessionId -ne $session -or $helper.Path -ne $exe -or $helper.Id -eq [ShellProbe]::Shell()) {
        $helper.Dispose()
        throw 'Not a separate Settings helper for this test.'
    }
    return $helper
}
function Select-VisitButton($Helper, [int]$Stage, [int]$Button) {
    $handle = [ShellProbe]::SettingsDialog($Stage,$Helper.Id)
    Assert-ShellOwner
    if ($Helper.HasExited -or ![ShellProbe]::Choose($handle,$Helper.Id,$Stage,$Button)) {
        throw "Cannot choose $Button on the Settings dialog."
    }
}
function Test-MousePanel($Data) {
    $existing = @([ShellProbe]::Windows() | Select-Object -ExpandProperty hwnd)
    $helper = Get-VisitPrompt -Mouse
    try {
        Select-VisitButton $helper 101 102
        if (!$helper.WaitForExit(5000) -or $helper.ExitCode) { throw 'Mouse settings helper did not complete.' }
        $opened = Wait-Probe {
            foreach ($item in [ShellProbe]::Windows()) {
                if (!$item.visible -or $item.cloaked -gt 0 -or $item.cls -ne '#32770' -or $item.hwnd -in $existing) { continue }
                $process = Get-Process -Id $item.pid -ErrorAction Ignore
                if (!$process) { continue }
                try {
                    if ($process.SessionId -eq $session -and $process.Modules.ModuleName -contains 'main.cpl') {
                        $Data.mousePanel = $item
                        return $true
                    }
                } finally { $process.Dispose() }
            }
            return $false
        } 10
        if (!$opened) {
            Show-Probe 'no Mouse Properties' -List
            throw 'No new visible Mouse Properties dialog backed by main.cpl.'
        }
        $panel = $Data.mousePanel
        if (![ShellProbe]::ClosePanel([IntPtr]$panel.hwnd,$panel.pid)) { throw 'Could not close mouse controls.' }
        Wait-Probe { [ShellProbe]::Owner([IntPtr]$panel.hwnd) -ne $panel.pid } 5
    } finally { $helper.Dispose() }
}
function Invoke-SettingsRequest([int]$Shell, [string]$Uri, [switch]$Relay) {
    Assert-ShellOwner
    if (!$Uri) {
        [ShellProbe]::Chord(0x5b,0x49)
    } elseif ($Relay) {
        if (![ShellProbe]::SettingsLink($Shell,$Uri)) { throw "Rejected Settings link $Uri." }
    } else {
        $attempt = [Diagnostics.Process]::Start((New-ProbeStart '--open-settings' $Uri))
        try {
            if (!(Wait-Probe { $attempt.HasExited } 8) -or $attempt.ExitCode) { throw "Could not route $Uri." }
        } finally { $attempt.Dispose() }
    }
}
function Test-SettingsHub([int]$Shell, [string]$Uri, [switch]$Relay) {
    if ([ShellProbe]::SettingsHub($Shell) -ne [IntPtr]::Zero -or (Get-SettingsWindow)) {
        throw 'Settings already visible before this request.'
    }
    $display = $Uri -eq 'ms-settings:display'
    $software = $Uri -in 'ms-settings:appsfeatures','control appwiz.cpl','control /name Microsoft.ProgramsAndFeatures'
    $folders = @([ShellProbe]::Windows() | Where-Object cls -in 'CabinetWClass','ExploreWClass' | Select-Object -ExpandProperty hwnd)
    try {
        Invoke-SettingsRequest $Shell $Uri -Relay:$Relay
        if (!(Wait-Probe {
            $panel = [ShellProbe]::SettingsHub($Shell)
            $panel -ne [IntPtr]::Zero -and $panel -eq [ShellProbe]::GetForegroundWindow() -and
                [ShellProbe]::Display($panel) -eq $display -and [ShellProbe]::Software($panel) -eq $software
        } 8)) { throw 'The requested Tsuta Settings page did not take focus.' }
        $hub = [ShellProbe]::SettingsHub($Shell)
        if ($display -or $software) {
            # A second request to an already open page must reuse that pane.
            Invoke-SettingsRequest $Shell $Uri -Relay:$Relay
        }
        Start-Sleep -Milliseconds 350
        Assert-ShellOwner
        if ([ShellProbe]::SettingsHub($Shell) -ne $hub -or [ShellProbe]::GetForegroundWindow() -ne $hub -or
            [ShellProbe]::Display($hub) -ne $display -or [ShellProbe]::Software($hub) -ne $software -or
            [ShellProbe]::SettingsDialog(101,0) -ne [IntPtr]::Zero -or (Get-SettingsWindow)) {
            throw 'Settings lost focus, changed page or opened a Windows prompt.'
        }
        foreach ($window in [ShellProbe]::Windows()) {
            if ($window.visible -and $window.cls -in 'CabinetWClass','ExploreWClass' -and $window.hwnd -notin $folders) {
                throw 'Settings opened a File Explorer folder.'
            }
        }
    } catch {
        Show-Probe 'unexpected Settings route' -List
        throw
    } finally {
        # Escape backs out of each nested page before it closes the hub.
        for ($level=0; $level -lt 4; $level++) {
            Assert-ShellOwner
            $panel = [ShellProbe]::SettingsHub($Shell)
            if ($panel -eq [IntPtr]::Zero -or ![ShellProbe]::Escape($panel,$Shell)) { break }
            Start-Sleep -Milliseconds 200
        }
    }
    Wait-Probe {
        [ShellProbe]::SettingsHub($Shell) -eq [IntPtr]::Zero -and
        [ShellProbe]::SettingsDialog(101,0) -eq [IntPtr]::Zero -and !(Get-SettingsWindow)
    } 5
}
function Test-SettingsVisit([switch]$CloseWindow) {
    $record = [ordered]@{ phase=$(if ($CloseWindow) { 'visitAuto' } else { 'visit' }) }
    $child = Enter-Shell 'Settings switch' $record
    $helper = $null
    $record.shell = $child.Id
    $script:activeProbe = @{ process=$child; stage='Settings startup'; data=$record }
    try {
        if (!(Wait-Probe { [ShellProbe]::Value('Ready') -eq 1 } 8)) { throw 'Shell not ready for Settings.' }
        if (!$CloseWindow) {
            Test-Feature $record 'hub' { Test-SettingsHub $child.Id }
            Test-Feature $record 'displayLink' { Test-SettingsHub $child.Id 'ms-settings:display' -Relay }
            Test-Feature $record 'displayCommand' { Test-SettingsHub $child.Id 'ms-settings:display' }
            Test-Feature $record 'mouseLink' { Test-SettingsHub $child.Id 'ms-settings:mousetouchpad' -Relay }
            Test-Feature $record 'soundCommand' { Test-SettingsHub $child.Id 'ms-settings:sound' }
            Test-Feature $record 'softwareLink' { Test-SettingsHub $child.Id 'ms-settings:appsfeatures' -Relay }
            Test-Feature $record 'softwareCommand' { Test-SettingsHub $child.Id 'control appwiz.cpl' }
            Test-Feature $record 'softwareName' { Test-SettingsHub $child.Id 'control /name Microsoft.ProgramsAndFeatures' }
            Test-Feature $record 'cancel' {
                $cancel = Get-VisitPrompt -Unmapped
                try {
                    Select-VisitButton $cancel 101 2
                    $cancel.WaitForExit(5000) -and !$cancel.ExitCode -and !(Get-SettingsWindow)
                } finally { $cancel.Dispose() }
            }
            Test-Feature $record 'classic' { Test-MousePanel $record }
        }
        if (Get-SettingsWindow) { throw 'Settings already visible before the visit.' }
        $script:activeProbe.stage = 'Windows Settings request'
        $helper = Get-VisitPrompt
        $record.helper = $helper.Id
        # Only this explicit click is allowed to hand shell ownership away.
        Select-VisitButton $helper 101 101
        $script:activeProbe = $null
        Test-Feature $record 'explorer' {
            Wait-Probe { $child.HasExited -and !$child.ExitCode -and (Test-Owner 'explorer') } 60
        }
        $record.explorerPid = [ShellProbe]::Shell()
        Test-Feature $record 'settings' {
            # Leave Settings open through the sign-in and Return checks.
            try { (Wait-Settings $record 30) -and (Test-Owner 'explorer') }
            finally { Show-Probe 'Settings visit' -List }
        }
        Test-Feature $record 'signInRestart' {
            # userinit can immediately start the configured sign-in command
            # again after the desktop exits. Only Resume may reclaim it.
            if ($helper.HasExited -or !(Test-Owner 'explorer')) { throw 'Settings visit ended too soon.' }
            Invoke-ShellCommand '--shell'
            (Test-Owner 'explorer') -and [ShellProbe]::Shell() -eq $record.explorerPid -and !$helper.HasExited
        }
        Test-Feature $record 'returned' {
            if (!(Wait-Probe { [ShellProbe]::SettingsDialog(103,$helper.Id) -ne [IntPtr]::Zero } 20)) {
                throw 'Missing button to return to Tsuta.'
            }
            if (!(Test-Owner 'explorer') -or [ShellProbe]::Shell() -ne $record.explorerPid) { throw 'Explorer changed during the visit.' }
            $app = Get-SettingsWindow
            if (!$app -or $app.Id -ne $record.settingsPid -or
                $app.Path -ne (Join-Path $env:windir 'ImmersiveControlPanel\SystemSettings.exe')) {
                throw 'The original Settings window was not open at Return.'
            }
            $frame = [ShellProbe]::AppWindow($app.Id)
            $record.frame = [ShellProbe]::Describe($frame)
            $owner = $record.frame.pid
            if ($frame -eq [IntPtr]::Zero -or ($owner -ne $app.Id -and
                ($record.frame.process -ne 'ApplicationFrameHost' -or $app.Id -notin $record.frame.hosted))) {
                throw 'Unexpected Settings frame owner.'
            }
            if ($CloseWindow) {
                if (![ShellProbe]::CloseFrame($app.Id,$frame)) { throw 'Could not dismiss the Settings window.' }
            } else {
                Select-VisitButton $helper 103 103
            }
            # A host can outlive the app. Check the actual top-level frame,
            # including the interval before the replacement shell is ready.
            $record.closed = Wait-Probe {
                if (![ShellProbe]::VisibleFrame($frame,$owner) -and !(Get-SettingsWindow)) { return $true }
                if ([ShellProbe]::Shell() -ne $record.explorerPid) { throw 'Shell changed with Settings still visible.' }
                return $false
            } 12
            if (!$record.closed) { throw 'The Settings frame did not close.' }
            Wait-Probe {
                $helper.HasExited -and !$helper.ExitCode -and [ShellProbe]::Shell() -ne $child.Id -and
                (Test-Owner 'tsuta-win') -and [ShellProbe]::Value('Ready') -eq 1 -and [ShellProbe]::Icons() -and
                ![ShellProbe]::VisibleFrame($frame,$owner) -and !(Get-SettingsWindow)
            } 45
        }
        $record.returnPid = [ShellProbe]::Shell()
        Show-Shell 'after Settings'
    } finally {
        $script:activeProbe = $null
        if ($helper) { $helper.Dispose() }
        $child.Dispose()
        Write-Host ($record | ConvertTo-Json -Depth 7 -Compress)
    }
}
function Invoke-ShellCommand([string]$Argument) {
    $child = Start-Process -FilePath $exe -ArgumentList $Argument -PassThru -WindowStyle Hidden
    try {
        if (!$child.WaitForExit(90000)) { throw "$Argument timed out." }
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
        if ($Round -eq 1 -and !(Wait-Probe { [ShellProbe]::Value('Ready') -eq 1 -and [ShellProbe]::Icons() } 8)) {
            throw 'Recovered shell did not finish starting the tray and icons.'
        }
    } finally { $owned.Dispose() }
}
function Test-RunnerActive {
    return [bool](Get-Process -Name tsuta-win -ErrorAction Ignore |
        Where-Object { $_.SessionId -eq $session -and $_.Path -eq $exe })
}
function Restore-Explorer {
    # Each step gets a chance even after a failed or timed-out leave request.
    if (![ShellProbe]::Shell() -and (Test-RunnerActive)) {
        # The watcher may still be creating the replacement desktop.
        [void](Wait-Probe { [ShellProbe]::Shell() -or !(Test-RunnerActive) } 20)
    }
    Invoke-Check 'cleanup leave' {
        if (Test-Owner 'tsuta-win' -DesktopOnly) { Invoke-ShellCommand '--leave-shell' }
    }
    Invoke-Check 'cleanup quit' {
        if (Test-RunnerActive) { Invoke-ShellCommand '--quit' }
    }
    Invoke-Check 'repair incomplete desktop' {
        if (!(Test-Owner 'explorer') -and ![ShellProbe]::Shell()) {
            Show-Shell 'repair'
            # This path also repairs a tray-only Explorer after the shell
            # process has already gone. A second explorer.exe would open a folder.
            try { Invoke-ShellCommand '--leave-shell' }
            finally { if ((Test-Owner 'explorer') -and (Test-RunnerActive)) { Invoke-ShellCommand '--quit' } }
        }
    }
    Invoke-Check 'cleanup Explorer' {
        if (![ShellProbe]::Shell() -and ![ShellProbe]::Tray()) {
            Write-Host 'Starting Explorer on the unclaimed desktop.'
            Start-Process -FilePath $explorer
        }
        if (!(Wait-Probe { Test-Owner 'explorer' })) {
            Show-Probe 'incomplete recovery' -List
            if (![ShellProbe]::Shell()) {
                # A working fallback desktop is better than leaving no shell
                # if Windows itself cannot restart. Still fail this test.
                $fallback = Enter-Shell 'last resort desktop'
                $fallback.Dispose()
            }
            throw 'Explorer did not recover both desktop and tray.'
        }
    }
    Invoke-Check 'cleanup processes' {
        if (!(Wait-Probe { !(Test-RunnerActive) } 10)) { throw 'A test process is still running.' }
    }
    Show-Shell 'restored'
}
$session = (Get-Process -Id $PID).SessionId
if (![Environment]::UserInteractive -or $session -eq 0) {
    throw 'No interactive desktop. Shell switch, input, Store, Settings and recovery remain untested.'
}
Add-Type -AssemblyName System.Windows.Forms
$explorer = Join-Path $env:windir 'explorer.exe'
if ([ShellProbe]::Shell() -and !(Test-Owner 'explorer')) { throw 'The current desktop is not Explorer.' }

$outDirectory = if ($env:HOSTED_OUT) { $env:HOSTED_OUT } else { Join-Path $env:RUNNER_TEMP 'shell-results' }
[void][IO.Directory]::CreateDirectory($outDirectory)
. (Join-Path $PSScriptRoot 'shell-errors.ps1')
. (Join-Path $PSScriptRoot 'shell-pixels.ps1')
. (Join-Path $PSScriptRoot 'test-shell-capture.ps1')

$before = [ordered]@{ phase='before' }
$live = [ordered]@{ phase='live' }
$runnerWindows = [Collections.Generic.List[object]]::new()
try {
    Invoke-Check 'configure crash capture' { Enable-ShellDumps }
    # Use the same clear desktop for both the Explorer and Tsuta sessions.
    # A pre-existing paging file notice or runner terminal can take focus.
    # Never hide a dialog opened during a test or by one of the programs.
    Invoke-Check 'prepare runner desktop' {
        foreach ($app in [ShellProbe]::Windows()) {
            if (!$app.visible -or $app.iconic) { continue }
            $notice = $app.cls -eq '#32770' -and $app.process -eq 'SystemPropertiesPerformance'
            $terminal = ($app.cls -eq 'CASCADIA_HOSTING_WINDOW_CLASS' -and $app.process -eq 'WindowsTerminal') -or
                        ($app.cls -eq 'ConsoleWindowClass' -and $app.process -eq 'conhost')
            if (!$notice -and !$terminal) { continue }
            $window = [IntPtr]$app.hwnd
            $process = Get-Process -Id $app.pid -ErrorAction Ignore
            if (!$process -or $process.SessionId -ne $session -or
                ($notice -and $process.Path -ne (Join-Path ([Environment]::SystemDirectory) 'SystemPropertiesPerformance.exe')) -or
                [ShellProbe]::Owner($window) -ne $app.pid) { continue }
            $runnerWindows.Add($app)
            [void][DesktopPixels]::ShowWindowAsync($window,0)
            if (!(Wait-Probe { ![DesktopPixels]::IsWindowVisible($window) } 4)) { throw 'Runner window still visible.' }
            Write-Host "Temporarily hid the runner $($app.process) window."
        }
    }
    Invoke-Check 'baseline' { Test-Session $before }
    Write-Host ($before | ConvertTo-Json -Depth 7 -Compress)

    $oldDpi = [DesktopPixels]::SetThreadDpiAwarenessContext([IntPtr](-4))
    try {
        Invoke-Check 'desktop fixture' { New-PixelFixture }
        Invoke-Check 'live' { Test-OwnedSession $live }
    } finally {
        Invoke-Check 'restore desktop fixture' { Restore-PixelFixture }
        [void][DesktopPixels]::SetThreadDpiAwarenessContext($oldDpi)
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
    try {
        Invoke-Check 'explicit return' {
            $child = Enter-Shell 'return switch'
            try {
                if (!(Wait-Probe { [ShellProbe]::Value('Ready') -eq 1 -and $child.Id -eq [ShellProbe]::Shell() } 8)) {
                    throw 'No desktop to leave.'
                }
                Invoke-ShellCommand '--leave-shell'
                if (!(Wait-Probe { Test-Owner 'explorer' })) { throw 'Explorer did not resume desktop and tray ownership.' }
                Show-Shell 'explicit return'
            } finally { $child.Dispose() }
        }
    } finally { Restore-Explorer }

    try { Invoke-Check 'Settings visit' { Test-SettingsVisit } }
    finally { Restore-Explorer }
    try { Invoke-Check 'Settings auto-return' { Test-SettingsVisit -CloseWindow } }
    finally { Restore-Explorer }

    $oldDpi = [DesktopPixels]::SetThreadDpiAwarenessContext([IntPtr](-4))
    try { Invoke-Check 'replacement bar' { Test-ReplacementBar } }
    finally { [void][DesktopPixels]::SetThreadDpiAwarenessContext($oldDpi) }
} catch {
    Add-Failure 'supervisor' "$($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))"
} finally {
    $script:activeProbe = $null
    try { Restore-Explorer }
    finally {
        try { Invoke-Check 'shell report' { Show-ShellErrors } }
        finally {
            foreach ($app in $runnerWindows) {
                $window = [IntPtr]$app.hwnd
                if ([ShellProbe]::Owner($window) -eq $app.pid) {
                    [void][DesktopPixels]::ShowWindowAsync($window,4)
                }
            }
            Disable-ShellDumps
        }
    }
}
Write-Host (@{phase='summary'; failures=$failures} | ConvertTo-Json -Compress)
if ($failures.Count) { throw ('Shell checks failed for ' + ($failures -join ', ')) }
