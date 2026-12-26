# Run on a disposable hosted Windows desktop only. No persistent shell selection.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Bin, [switch]$Hosted)
$ErrorActionPreference = 'Stop'
if (!$Hosted -or $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_ACTIONS -ne 'true') {
    throw 'This test changes the live shell. Use -Hosted on a disposable Windows Actions runner.'
}
$exe = (Resolve-Path -LiteralPath (Join-Path $Bin 'tsuta-win.exe')).Path
if ($env:TSUTA_HOME) { throw 'Use a fresh runner without TSUTA_HOME. Trial mode suppresses keyboard hooks.' }
if (Get-Process -Name tsuta-win -ErrorAction Ignore) { throw 'A different Tsuta session is already active.' }
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class ShellProbe {
    [DllImport("user32.dll")] public static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] static extern bool SystemParametersInfoW(uint action, uint value, out int data, uint flags);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindowEx(IntPtr root, IntPtr after, string cls, string title);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern int GetKeyboardLayoutList(int n, IntPtr layouts);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr GetProp(IntPtr hwnd, string name);
    [DllImport("user32.dll")] static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr tag);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, EnumWindow visit, IntPtr data);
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
    public static int Activate(string id) {
        int pid;
        int hr = ((IActivation)new Activation()).ActivateApplication(id, "", 2, out pid);
        return hr < 0 ? hr : pid;
    }
    public static int Owner(IntPtr hwnd) {
        int pid;
        GetWindowThreadProcessId(hwnd, out pid);
        return pid;
    }
    public static IntPtr Child(IntPtr root, string cls) {return FindWindowEx(root,IntPtr.Zero,cls,null);}
    public static int Shell() {return Owner(GetShellWindow());}
    public static int Tray() {return Owner(Child(IntPtr.Zero,"Shell_TrayWnd"));}
    public static uint Immersive() {return unchecked((uint)GetProp(GetShellWindow(),"Tsuta.Win.Immersive").ToInt64());}
    public static int Front() {return Owner(GetForegroundWindow());}
    public static int Notifications() {
        int value;
        int hr=SHQueryUserNotificationState(out value);
        return hr<0 ? hr : value;
    }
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
    public static bool Icons() {
        var view = Child(GetShellWindow(), "SHELLDLL_DefView");
        var list = Child(view,"SysListView32");
        return view!=IntPtr.Zero && IsWindowVisible(list) && Owner(list)==Shell();
    }
    public static bool Reserved() {
        var data = new Bar();
        data.size = Marshal.SizeOf(data);
        return SHAppBarMessage(5, ref data) != UIntPtr.Zero && data.edge==1 && data.right>data.x && data.bottom>data.y;
    }
    public static bool Visible(int pid) {
        var w = IntPtr.Zero;
        while ((w=FindWindowEx(IntPtr.Zero,w,null,null))!=IntPtr.Zero) {
            int cloaked;
            if(!IsWindowVisible(w) || (DwmGetWindowAttribute(w,14,out cloaked,4)==0 && cloaked!=0)) continue;
            if(Owner(w)==pid) return true;
            // Windows 10 hosts a package's child window in ApplicationFrameHost.
            bool seen=false;
            EnumChildWindows(w,delegate(IntPtr child,IntPtr unused){
                seen=Owner(child)==pid && IsWindowVisible(child);
                return !seen;
            },IntPtr.Zero);
            if(seen) return true;
        }
        return false;
    }
    public static bool BarClient(IntPtr window) {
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
    }
    public static bool TrayClient(IntPtr window) {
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
    }
    public static bool Virtual() {
        int current; Guid id;
        var manager = (IVirtualDesktopManager)new DesktopManager();
        var window = GetForegroundWindow();
        return manager.IsWindowOnCurrentVirtualDesktop(window,out current)>=0 && current!=0 && manager.GetWindowDesktopId(window,out id)>=0 && id!=Guid.Empty;
    }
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
function Test-Owner([string]$Name) {
    $number = [ShellProbe]::Shell()
    if (!$number -or [ShellProbe]::Tray() -ne $number) { return $false }
    $process = Get-Process -Id $number -ErrorAction Ignore
    return $process -and $process.ProcessName -eq $Name
}
function Test-Input($Data) {
    $first = [System.Windows.Forms.Form]::new()
    $second = [System.Windows.Forms.Form]::new()
    $entry = [System.Windows.Forms.TextBox]::new()
    try {
        $first.Text = 'Shell probe A'
        $second.Text = 'Shell probe B'
        $second.Controls.Add($entry)
        # Grouped Alt+Tab goes to a different application. These windows
        # are otherwise just two instances of the same PowerShell host.
        [ShellProbe]::Group($first.Handle,'Tsuta.Shell.Probe.A')
        [ShellProbe]::Group($second.Handle,'Tsuta.Shell.Probe.B')
        $first.Show()
        $first.Activate()
        $focused = Wait-Probe { [ShellProbe]::GetForegroundWindow() -eq $first.Handle } 3
        $second.Show()
        $second.Activate()
        [void]$entry.Focus()
        $Data.focus = $focused -and (Wait-Probe { [ShellProbe]::GetForegroundWindow() -eq $second.Handle } 3)
        if ($Data.phase -eq 'live') {
            $Data.client = [ShellProbe]::BarClient($first.Handle)
            $Data.trayClient = [ShellProbe]::TrayClient($first.Handle)
        }
        if (!$Data.focus) { return }
        try { $Data.virtual = [ShellProbe]::Virtual() } catch { $Data.virtual = $false }
        try { $Data.ime = [ShellProbe]::Ime($entry.Handle) } catch { $Data.ime = $false }
        # The only synthetic input is on this disposable hosted desktop.
        if ([ShellProbe]::GetForegroundWindow() -eq $second.Handle) {
            [ShellProbe]::Chord(0x12,0x09)
            $Data.altTab = Wait-Probe { [ShellProbe]::GetForegroundWindow() -eq $first.Handle } 3
            if ($Data.altTab) {
                [ShellProbe]::Chord(0x12,0x09)
                $Data.altTabBack = Wait-Probe { [ShellProbe]::GetForegroundWindow() -eq $second.Handle } 3
            }
        }
        if ($Data.phase -eq 'live' -and [ShellProbe]::GetForegroundWindow() -eq $second.Handle) {
            $Data.clipboardPanel = 'unavailable'
            try {
                foreach ($sample in 'first shell sample','second shell sample') {
                    [System.Windows.Forms.Clipboard]::SetText($sample)
                    Start-Sleep -Milliseconds 300
                    [System.Windows.Forms.Application]::DoEvents()
                }
                [ShellProbe]::Chord(0x5b,0x56)
                $Data.clipboardPanel = Wait-Probe {
                    [ShellProbe]::Front() -eq $Data.shell -and [ShellProbe]::GetForegroundWindow() -ne [ShellProbe]::GetShellWindow()
                } 4
                if ($Data.clipboardPanel) {
                    [System.Windows.Forms.SendKeys]::SendWait('{HOME}{DOWN}{ENTER}')
                    $Data.clipboardRecall = Wait-Probe { $entry.Text -eq 'first shell sample' } 4
                    if ([ShellProbe]::Front() -eq $Data.shell) { [System.Windows.Forms.SendKeys]::SendWait('{ESC}') }
                }
            } catch { $Data.clipboardPanel = 'unavailable' }
        }
    } finally {
        foreach ($form in $first,$second) {
            if ($form.IsHandleCreated) {
                try { [ShellProbe]::Group($form.Handle,'') } catch { Write-Warning 'Could not clear the test window app ID.' }
            }
        }
        $first.Dispose()
        $second.Dispose()
    }
}
function Test-SettingsWindow {
    foreach ($item in @(Get-Process -Name SystemSettings -ErrorAction Ignore)) {
        if ([ShellProbe]::Visible($item.Id)) { return $true }
    }
    return $false
}
function Test-Session([string]$Phase) {
    $data = [ordered]@{
        phase=$Phase
        shell=[ShellProbe]::Shell()
        tray=[ShellProbe]::Tray()
        layouts=[ShellProbe]::Layouts()
        notificationState=[ShellProbe]::Notifications()
        windowsSnap=[ShellProbe]::WindowsSnap()
        icons=[ShellProbe]::Icons()
        bar=[ShellProbe]::Reserved()
    }
    if ($Phase -eq 'live') {
        [void](Wait-Probe { [ShellProbe]::Immersive() -ne 0 } 8)
        $data.immersive = '0x{0:X8}' -f [ShellProbe]::Immersive()
        foreach ($name in 'ShellReadyEvent','ShellStartupEvent') {
            try {
                $signal = [Threading.EventWaitHandle]::OpenExisting("Local\$name")
                try { $data[$name] = $signal.WaitOne(0) } finally { $signal.Dispose() }
            } catch { $data[$name] = $false }
        }
    }
    if ($Phase -eq 'live') {
        [ShellProbe]::Chord(0x5b,0x49)
        $data.settingsShortcut = Wait-Probe { Test-SettingsWindow } 8
    }
    $data.settings = $data.settingsShortcut -eq $true
    if (!$data.settings) {
        try {
            Start-Process 'ms-settings:'
            $data.settings = Wait-Probe { Test-SettingsWindow } 8
        } catch { $data.settings = $false }
    }
    $data.store='unavailable'
    if (Test-Path 'Registry::HKEY_CLASSES_ROOT\ms-windows-store') {
        try {
            $app = [ShellProbe]::Activate('Microsoft.WindowsStore_8wekyb3d8bbwe!App')
            $data.activation = $app
            $data.store = ($app -gt 0 -and (Wait-Probe { [ShellProbe]::Visible($app) } 8))
        } catch { $data.store = $false }
    }
    try {
        $json = & powershell.exe -NoProfile -NonInteractive -STA -File (Join-Path $PSScriptRoot 'shell-toast.ps1')
        if ($LASTEXITCODE -eq 0) { $data.toast = $json | ConvertFrom-Json }
    } catch { $data.toast = 'unavailable' }
    Test-Input $data
    Write-Host ($data | ConvertTo-Json -Compress)
    return $data
}
if (![Environment]::UserInteractive -or (Get-Process -Id $PID).SessionId -eq 0) {
    Write-Warning 'No interactive desktop. Shell switch, input, Store, Settings and recovery remain untested.'
    return
}
Add-Type -AssemblyName System.Windows.Forms
$before = [ShellProbe]::Shell()
if ($before -and !(Test-Owner 'explorer')) { throw 'The current desktop is not Explorer.' }
$reference = Test-Session 'before'
if ($reference.store -eq $true) {
    $instance = Get-Process -Id $reference.activation -ErrorAction Ignore
    if ($instance) { [void]$instance.CloseMainWindow() }
    if (!(Wait-Probe { ![ShellProbe]::Visible($reference.activation) } 5)) {
        throw 'Baseline Store window stayed open. A second launch would not be conclusive.'
    }
}
if ($reference.settings) {
    foreach ($item in @(Get-Process -Name SystemSettings -ErrorAction Ignore)) { [void]$item.CloseMainWindow() }
    if (!(Wait-Probe { !(Get-Process -Name SystemSettings -ErrorAction Ignore | Where-Object { [ShellProbe]::Visible($_.Id) }) } 5)) {
        throw 'Baseline Settings window stayed open. A second launch would not be conclusive.'
    }
}
$failures = [Collections.Generic.List[string]]::new()
try {
    $first = Start-Process -FilePath $exe -ArgumentList '--shell-live' -PassThru
    if (!(Wait-Probe { (Test-Owner 'tsuta-win') -and [ShellProbe]::Icons() })) {
        throw "No replacement desktop and tray. Exit code=$($first.ExitCode), shell=$([ShellProbe]::Shell()), tray=$([ShellProbe]::Tray())"
    }
    $after = Test-Session 'live'
    # Keep the recovery tests independent of missing client features.
    if (!$after.bar -or !$after.client) { $failures.Add('appbar reservation') }
    if (!$after.trayClient) { $failures.Add('notification icon registration') }
    if ($reference.settings -and $after.focus -and !$after.settingsShortcut) { $failures.Add('Win+I') }
    if (!$after.ShellReadyEvent -or !$after.ShellStartupEvent) { $failures.Add('shell ready events') }
    foreach ($name in 'settings','store','focus','ime','virtual','altTab','altTabBack') {
        if ($reference[$name] -eq $true -and $after[$name] -ne $true) { $failures.Add($name) }
    }
    if ($after.focus -and $after.altTabBack -and 'unavailable' -ne $after.clipboardPanel -and !$after.clipboardRecall) {
        $failures.Add('clipboard recall')
    }
    foreach ($name in 'submitted','history') {
        if ($reference.toast.$name -eq $true -and $after.toast.$name -ne $true) { $failures.Add("toast $name") }
    }
    if (!(Test-Owner 'tsuta-win')) { throw 'Activation replaced the shell' }
    foreach ($round in 1..2) {
        $old = [ShellProbe]::Shell()
        $owned = Get-Process -Id $old
        if (!$owned -or $owned.Path -ne $exe) { throw 'Refusing to end an unrelated process' }
        $owned.Kill()
        $next = if ($round -eq 1) { 'tsuta-win' } else { 'explorer' }
        if (!(Wait-Probe { [ShellProbe]::Shell() -ne $old -and (Test-Owner $next) })) {
            throw "After crash $round expected $next"
        }
        Write-Host "crash $round -> $next"
    }
    if ($reference.windowsSnap -ge 0 -and [ShellProbe]::WindowsSnap() -ne $reference.windowsSnap) {
        $failures.Add('Windows snap after recovery')
    }
    $second = Start-Process -FilePath $exe -ArgumentList '--shell-live' -PassThru
    if (!(Wait-Probe { (Test-Owner 'tsuta-win') -and [ShellProbe]::Icons() })) { throw 'Second switch failed' }
    $leave = Start-Process -FilePath $exe -ArgumentList '--leave-shell' -PassThru
    if (!$leave.WaitForExit(30000) -or $leave.ExitCode -or !(Wait-Probe { Test-Owner 'explorer' })) { throw 'Live return failed' }
    Write-Host 'Explorer owns desktop and tray again.'
} finally {
    if ((Get-Process -Id ([ShellProbe]::Shell()) -ErrorAction Ignore).Path -eq $exe) {
        $leave = Start-Process -FilePath $exe -ArgumentList '--leave-shell' -PassThru
        [void]$leave.WaitForExit(30000)
    }
    if (![ShellProbe]::Shell()) { Start-Process -FilePath (Join-Path $env:WINDIR 'explorer.exe') }
    if (Get-Process -Name tsuta-win -ErrorAction Ignore | Where-Object Path -EQ $exe) {
        $quit = Start-Process -FilePath $exe -ArgumentList '--quit' -PassThru
        [void]$quit.WaitForExit(30000)
    }
}
if ($failures.Count) { throw ('Shell checks failed for ' + ($failures -join ', ')) }
