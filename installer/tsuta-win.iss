; One per-user installation, including upgrades of Tsuta Trellis 0.1.x.
#define Name "Tsuta Win"
#define Program "tsuta-win.exe"
#define Trellis "tsuta-trellis.exe"
#define Tools "tsuta-tools.exe"
#define Components "tsuta-components.exe"
#define Page "https://github.com/Phytoritas/tsuta-win"

[Setup]
AppId={{5B0C2C52-3F0B-4B0E-9C5E-7D3A6E1F42B8}
AppName={#Name}
AppVersion={#Version}
AppVerName={#Name} {#Version}
AppPublisher=Phytoritas
AppPublisherURL=https://phytoritas.github.io/tsuta-win/
AppSupportURL={#Page}/issues
AppUpdatesURL={#Page}/releases
AppCopyright=Copyright (c) 2026 Phytoritas
VersionInfoVersion={#Version}
SetupArchitecture=x64
MinVersion=10.0.19041
PrivilegesRequired=lowest
DefaultDirName={code:InstallFolder}
UsePreviousAppDir=yes
; The old startup and desktopicon tasks belonged to Trellis alone.
UsePreviousTasks=no
DisableProgramGroupPage=yes
DisableReadyPage=yes
CloseApplications=no
UninstallDisplayName={#Name}
UninstallDisplayIcon={app}\{#Program}
SetupIconFile=..\crates\win\icon\tsuta-win.ico
WizardStyle=modern dynamic windows11
WizardImageFile=pictures\side-light.png
WizardImageFileDynamicDark=pictures\side-dark.png
WizardSmallImageFile=pictures\logo.png
WizardSmallImageFileDynamicDark=pictures\logo.png
ShowLanguageDialog=no
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir=..\dist
OutputBaseFilename=Tsuta-Win-Setup

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"

[CustomMessages]
en.Trial=Run Setup outside your trial environment. Close the trial and open a new terminal first.
ko.Trial=시험용 프로그램을 닫은 뒤 새 터미널에서 다시 시도해 주세요.
en.Busy=Wait for file operations to finish and close Tsuta Trellis, Tsuta Win and its tools. Then try again.
ko.Busy=파일 작업이 끝나면 Tsuta Win과 Trellis, 열린 도구를 닫고 다시 시도해 주세요.
en.CannotRestore=Windows could not restore the previous settings. The programs have been kept. Repair the installation and try again.
ko.CannotRestore=Windows 설정을 되돌릴 수 없어 프로그램을 남겨 두었어요. 도구를 모두 닫고 설치 파일로 복구한 뒤 다시 시도해 주세요.
en.Refresh=The Windows components could not be updated. Close the tools and run Setup again.
ko.Refresh=Windows 구성 요소를 업데이트하지 못했어요. 도구를 모두 닫고 다시 설치해 주세요.
en.Notepad=Notepad
ko.Notepad=메모장
en.NotepadDefaults=Open Windows Default apps for Tsuta Notepad
ko.NotepadDefaults=Windows 기본 앱에서 Tsuta 메모장으로 열 파일 형식 선택
en.Calculator=Calculator
ko.Calculator=계산기
en.Tasks=Task Manager
ko.Tasks=작업 관리자
en.Registry=Registry Editor
ko.Registry=레지스트리 편집기
en.Events=Event Viewer
ko.Events=이벤트 뷰어
en.Devices=Device Manager
ko.Devices=장치 관리자
en.Disks=Disk Management
ko.Disks=디스크 관리
en.Player=Media Player
ko.Player=미디어 플레이어
en.RemoveSettings=Also delete the local data of Tsuta Win, Trellis and the tools, including notes, unsaved Notepad tabs, saved drawer copies, clipboard history, favorites, tags and settings?
ko.RemoveSettings=메모와 메모장의 저장하지 않은 탭, 서랍에 저장한 사본, 클립보드 기록, 즐겨찾기, 태그와 설정 등 Tsuta Win과 Trellis, 도구에 저장된 자료도 함께 지울까요?

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked
Name: "startup"; Description: "{cm:AutoStartProgram,{#Name}}"; Flags: unchecked

[InstallDelete]
Type: files; Name: "{app}\{#Program}-*.old"
Type: files; Name: "{app}\{#Trellis}-*.old"
Type: files; Name: "{app}\{#Tools}-*.old"

[Files]
Source: "..\target\release\{#Program}"; DestDir: "{app}"; BeforeInstall: SetAside('{#Program}'); AfterInstall: ClosePreviousDesktop; Flags: ignoreversion
Source: "..\target\release\{#Trellis}"; DestDir: "{app}"; BeforeInstall: SetAside('{#Trellis}'); Flags: ignoreversion
Source: "..\target\release\{#Tools}"; DestDir: "{app}"; BeforeInstall: SetAside('{#Tools}'); Flags: ignoreversion
Source: "..\target\release\{#Components}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\THIRD-PARTY-LICENSES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\crates\win\assets\*-OFL.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{app}\{#Program}"
Name: "{autoprograms}\Tsuta Trellis"; Filename: "{app}\{#Trellis}"
Name: "{autoprograms}\Tsuta Tools\Tsuta {cm:Notepad}"; Filename: "{app}\{#Tools}"; Parameters: "notepad"; IconFilename: "{app}\{#Tools}"; IconIndex: -101; AppUserModelID: "Phytoritas.TsutaWin.notepad"
Name: "{autoprograms}\Tsuta Tools\Tsuta {cm:Calculator}"; Filename: "{app}\{#Tools}"; Parameters: "calculator"; IconFilename: "{app}\{#Tools}"; IconIndex: -104; AppUserModelID: "Phytoritas.TsutaWin.calculator"
Name: "{autoprograms}\Tsuta Tools\Tsuta {cm:Tasks}"; Filename: "{app}\{#Tools}"; Parameters: "tasks"; IconFilename: "{app}\{#Tools}"; IconIndex: -103; AppUserModelID: "Phytoritas.TsutaWin.tasks"
Name: "{autoprograms}\Tsuta Tools\Tsuta {cm:Registry}"; Filename: "{app}\{#Tools}"; Parameters: "registry"; IconFilename: "{app}\{#Tools}"; IconIndex: -102; AppUserModelID: "Phytoritas.TsutaWin.registry"
Name: "{autoprograms}\Tsuta Tools\Tsuta {cm:Events}"; Filename: "{app}\{#Tools}"; Parameters: "events"; IconFilename: "{app}\{#Tools}"; IconIndex: -105; AppUserModelID: "Phytoritas.TsutaWin.events"
Name: "{autoprograms}\Tsuta Tools\Tsuta {cm:Devices}"; Filename: "{app}\{#Tools}"; Parameters: "devices"; IconFilename: "{app}\{#Tools}"; IconIndex: -106; AppUserModelID: "Phytoritas.TsutaWin.devices"
Name: "{autoprograms}\Tsuta Tools\Tsuta {cm:Disks}"; Filename: "{app}\{#Tools}"; Parameters: "disks"; IconFilename: "{app}\{#Tools}"; IconIndex: -107; AppUserModelID: "Phytoritas.TsutaWin.disks"
Name: "{autoprograms}\Tsuta Tools\Tsuta {cm:Player}"; Filename: "{app}\{#Tools}"; Parameters: "player"; IconFilename: "{app}\{#Tools}"; IconIndex: -108; AppUserModelID: "Phytoritas.TsutaWin.player"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\{#Program}"; Tasks: desktopicon

[Registry]
; Same value and Task Manager reset as Startup::set(true). Preserve Trellis startup.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"; ValueType: none; ValueName: "{#Name}"; Flags: deletevalue; Tasks: startup
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#Name}"; ValueData: """{app}\{#Program}"""; Tasks: startup

[Run]
Filename: "{app}\{#Program}"; Parameters: "{code:BarOptions}"; Description: "{cm:LaunchProgram,{#Name}}"; Flags: nowait postinstall skipifsilent; Check: OfferWin
Filename: "{app}\{#Program}"; Parameters: "--choose-notepad"; Description: "{cm:NotepadDefaults}"; Flags: nowait postinstall skipifsilent unchecked; Check: OfferNotepad

[UninstallDelete]
Type: files; Name: "{app}\{#Program}-*.old"
Type: files; Name: "{app}\{#Trellis}-*.old"
Type: files; Name: "{app}\{#Tools}-*.old"
Type: dirifempty; Name: "{app}"

[Code]
const
  Current = 'Software\Microsoft\Windows\CurrentVersion\';
  Run = Current + 'Run';
  Approved = Current + 'Explorer\StartupApproved\Run';
  Classes = 'Software\Classes\';

var
  HadTrellis, HadWin, RefreshFailed, StageDesktop, ShowNotepadChoice: Boolean;
  Options: String;
  OldWin, OldTrellis, OldTools: String;

{ The old source installer had no AppId. Recognize it only in its fixed
  directory with its own App Paths entry. Inno upgrades remember their directory. }
function InstallFolder(Param: String): String;
var
  Previous, Path: String;
begin
  Result := ExpandConstant('{autopf}\{#Name}');
  Previous := ExpandConstant('{autopf}\Tsuta Trellis');
  if RegQueryStringValue(HKCU, Current + 'App Paths\{#Trellis}', '', Path) and
     (CompareText(Path, Previous + '\{#Trellis}') = 0) and FileExists(Path) then
    Result := Previous;
end;

function Installed(ProgramName: String): String;
begin
  Result := ExpandConstant('{app}\') + ProgramName;
end;

function OfferWin: Boolean;
begin
  Result := not RefreshFailed and (Options <> '--shell-live');
end;

function OfferNotepad: Boolean;
begin
  Result := ShowNotepadChoice;
end;

function BarOptions(Param: String): String;
begin
  Result := Options;
end;

{ Only names its mutex after the data folder. Match the actual installation
  and exclude the document, icon and taskbar helper processes. }
procedure RememberWin;
var
  Locator, Service, Processes, Item: Variant;
  I: Integer;
  Line: String;
begin
  if HadWin or not FileExists(Installed('{#Program}')) then
    Exit;
  Locator := CreateOleObject('WbemScripting.SWbemLocator');
  Service := Locator.ConnectServer('.', 'root\cimv2');
  Processes := Service.ExecQuery('SELECT ExecutablePath, CommandLine FROM Win32_Process WHERE Name = ''{#Program}''');
  for I := 0 to Processes.Count - 1 do
  begin
    Item := Processes.ItemIndex(I);
    if VarIsNull(Item.ExecutablePath) or VarIsNull(Item.CommandLine) then
      Continue;
    if CompareText(Item.ExecutablePath, Installed('{#Program}')) = 0 then
    begin
      Line := ' ' + Lowercase(Item.CommandLine) + ' ';
      StringChangeEx(Line, '"', '', True);
      if (Pos(' --trellis-page-reader-v1 ', Line) = 0) and
         (Pos(' --tsuta-looks ', Line) = 0) and (Pos(' --watch-taskbar ', Line) = 0) and
         (Pos(' --watch-shell ', Line) = 0) and (Pos(' --read-tables ', Line) = 0) and
         (Pos(' --immersive-shell ', Line) = 0) and
         (Pos(' --windows-settings ', Line) = 0) and (Pos(' --folder-icons ', Line) = 0) and
         (Pos(' --forget-folder-icons ', Line) = 0) and (Pos(' --leave-shell ', Line) = 0) and
         (Pos(' --quit ', Line) = 0) and (Pos(' --forget ', Line) = 0) and
         (Pos(' --offer-notepad ', Line) = 0) and (Pos(' --choose-notepad ', Line) = 0) and
         (Pos(' --apply-components ', Line) = 0) and (Pos(' --refresh-components ', Line) = 0) then
      begin
        { Only forward fixed switches. A trial must stay a trial. }
        if (Pos(' --shell ', Line) > 0) or (Pos(' --shell-live ', Line) > 0) or (Pos(' --shell-recover ', Line) > 0) then
          Options := '--shell-live'
        else if not HadWin then
        begin
          if Pos(' --trial ', Line) > 0 then
            Options := '--trial';
          if Pos(' --no-keys ', Line) > 0 then
            Options := Trim(Options + ' --no-keys');
        end;
        HadWin := True;
      end;
    end;
  end;
end;

function Ask(ProgramName, Argument: String): Boolean;
var
  Code: Integer;
  Path: String;
begin
  Path := Installed(ProgramName);
  Result := not FileExists(Path);
  if not Result then
  begin
    Log('Requesting ' + ProgramName + ' ' + Argument);
    Result := ExecAndLogOutput(Path, Argument, ExpandConstant('{app}'), SW_HIDE, ewWaitUntilTerminated, Code, nil);
    if Result then
      Log(ProgramName + ' ' + Argument + ' returned ' + IntToStr(Code))
    else
      Log(ProgramName + ' failed to start: ' + SysErrorMessage(Code));
    Result := Result and (Code = 0);
  end;
end;

function CloseBoth: Boolean;
begin
  { Trellis waits for up to five seconds. Leave the bar up if a copy is busy. }
  Result := Ask('{#Trellis}', '--quit');
  if Result and not StageDesktop then
    Result := Ask('{#Program}', '--quit');
end;

{ Windows can immediately relaunch the sign-in program when 0.3.0 gives
  up the desktop. Put the handoff-aware program in place before asking
  that running version to leave. Never modify the user's sign-in choice. }
function PreviousDesktop: Boolean;
var
  VersionMS, VersionLS: Cardinal;
begin
  Result := HadWin and (Options = '--shell-live') and
    GetVersionNumbers(Installed('{#Program}'), VersionMS, VersionLS) and
    (VersionMS = 3) and (VersionLS = 0);
end;

procedure ClosePreviousDesktop;
begin
  if not StageDesktop then
    Exit;
  Log('Returning the 0.3.0 desktop through the updated program');
  if not Ask('{#Program}', '--quit') then
    RaiseException(CustomMessage('Busy'));
  StageDesktop := False;
end;

function InTrial: Boolean;
begin
  Result := (GetEnv('TSUTA_HOME') <> '') or (GetEnv('TRELLIS_HOME') <> '') or
    (GetEnv('TRELLIS_TEST_PIPE') <> '');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  if InTrial then
  begin
    Result := CustomMessage('Trial');
    Exit;
  end;
  { Remember across retries, even if only one of the two closed last time. }
  HadTrellis := HadTrellis or (FileExists(Installed('{#Trellis}')) and CheckForMutexes('Local\TsutaTrellis'));
  try
    RememberWin;
  except
    { WMI may be unavailable on a managed PC. Avoid restarting a trial as a real bar. }
    if FindWindowByClassName('TsutaWin') <> 0 then
    begin
      Result := CustomMessage('Busy');
      Exit;
    end;
  end;
  StageDesktop := PreviousDesktop;
  if not CloseBoth then
    Result := CustomMessage('Busy');
end;

function Released(Path: String): Boolean;
var
  FileHandle: TFileStream;
begin
  Result := True;
  if not FileExists(Path) then
    Exit;
  try
    FileHandle := TFileStream.Create(Path, fmOpenReadWrite or fmShareExclusive);
    FileHandle.Free;
  except
    Result := False;
  end;
end;

{ A reader or a taskbar helper can still hold the program after --quit releases its mutex. }
procedure SetAside(ProgramName: String);
var
  Path, Backup: String;
begin
  Path := Installed(ProgramName);
  if Released(Path) then
    Exit;
  Backup := Path + GetDateTimeString('-yyyymmddhhnnsszzz', #0, #0) + '.old';
  if RenameFile(Path, Backup) then
  begin
    if ProgramName = '{#Program}' then
      OldWin := Backup
    else if ProgramName = '{#Tools}' then
      OldTools := Backup
    else
      OldTrellis := Backup;
  end
  else if StageDesktop and (ProgramName = '{#Program}') then
    RaiseException(CustomMessage('Busy'));
end;

procedure ResumeProgram(ProgramName, Argument: String);
var
  Code: Integer;
begin
  Log('Resuming ' + ProgramName + ' ' + Argument);
  if not Exec(Installed(ProgramName), Argument, ExpandConstant('{app}'), SW_SHOWNORMAL, ewNoWait, Code) then
    Log('Could not resume ' + ProgramName + ': ' + SysErrorMessage(Code));
end;

procedure CurStepChanged(Step: TSetupStep);
begin
  if Step <> ssPostInstall then
    Exit;
  { Ordinary [Run] entries run before this step. Resume the live shell only
    after the new protected programs and per-user handlers are in place. }
  RefreshFailed := not Ask('{#Program}', '--refresh-components');
  if HadTrellis then
    ResumeProgram('{#Trellis}', '--tray --last-tabs');
  if RefreshFailed then
  begin
    SuppressibleMsgBox(CustomMessage('Refresh'), mbError, MB_OK, IDOK);
    Exit;
  end;
  if HadWin and (WizardSilent or (Options = '--shell-live')) then
    ResumeProgram('{#Program}', Options);
  if not WizardSilent then
    ShowNotepadChoice := Ask('{#Program}', '--offer-notepad');
end;

function GetCustomSetupExitCode: Integer;
begin
  Result := Ord(RefreshFailed);
end;

procedure DeinitializeSetup;
begin
  { A failed installation may have rolled back the new files. }
  if (OldWin <> '') and not FileExists(Installed('{#Program}')) then
    RenameFile(OldWin, Installed('{#Program}'));
  if (OldTrellis <> '') and not FileExists(Installed('{#Trellis}')) then
    RenameFile(OldTrellis, Installed('{#Trellis}'));
  if (OldTools <> '') and not FileExists(Installed('{#Tools}')) then
    RenameFile(OldTools, Installed('{#Tools}'));
end;

function AllReleased(ProgramName: String): Boolean;
var
  Found: TFindRec;
begin
  Result := Released(Installed(ProgramName));
  if Result and FindFirst(Installed(ProgramName) + '-*.old', Found) then
  try
    repeat
      Result := Released(Installed(Found.Name));
    until not Result or not FindNext(Found);
  finally
    FindClose(Found);
  end;
end;

{ At removal there is no next update to clean up a program that Windows still holds. }
function ReadyToRemove: Boolean;
var
  Attempt: Integer;
begin
  for Attempt := 1 to 150 do
  begin
    Result := AllReleased('{#Program}') and AllReleased('{#Trellis}') and
              AllReleased('{#Tools}') and Released(Installed('{#Components}'));
    if Result then
      Exit;
    Sleep(100);
  end;
end;

function StillAssigned(Key: String): Boolean;
var
  Command: String;
begin
  Result := RegQueryStringValue(HKCU, Classes + Key, '', Command) and
    (Pos('"' + Lowercase(Installed('{#Trellis}')) + '"', Lowercase(Command)) > 0);
end;

procedure ForgetStartup(Name, ProgramName, Tail: String);
var
  Path, Value, Key: String;
begin
  { A different copy may have taken over the name. Leave its values alone. }
  Path := Installed(ProgramName);
  Key := Current + 'App Paths\' + ProgramName;
  if RegQueryStringValue(HKCU, Key, '', Value) and (CompareText(Value, Path) = 0) then
    RegDeleteValue(HKCU, Key, '');
  { A 0.1.x key can be empty after --forget, since it predates the new ownership record. }
  RegDeleteKeyIfEmpty(HKCU, Key);
  if RegQueryStringValue(HKCU, Run, Name, Value) and (CompareText(Value, '"' + Path + '"' + Tail) = 0) then
    RegDeleteValue(HKCU, Run, Name);
  if not RegValueExists(HKCU, Run, Name) and not RegValueExists(HKCU, Key, '') then
    RegDeleteValue(HKCU, Approved, Name);
end;

procedure StopRemoval(Message: String);
begin
  Log('Stopping removal: ' + Message);
  SuppressibleMsgBox(Message, mbError, MB_OK, IDOK);
  Abort;
end;

{ When the file of the former wallpaper is gone, Windows shows our copy of it. --forget has removed the other copies. }
procedure RemoveWinData(Folder: String);
var
  Found: TFindRec;
  Kept: Boolean;
begin
  Kept := FindFirst(Folder + '\wallpaper\previous-*', Found);
  if Kept then
    FindClose(Found);
  if not Kept then
    DelTree(Folder, True, True, True)
  else if FindFirst(Folder + '\*', Found) then
  try
    repeat
      if (Found.Name <> '.') and (Found.Name <> '..') and (CompareText(Found.Name, 'wallpaper') <> 0) then
        DelTree(Folder + '\' + Found.Name, True, True, True);
    until not FindNext(Found);
  finally
    FindClose(Found);
  end;
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  WinData, TrellisData: String;
begin
  { After confirmation, while both programs are still available. }
  if Step = usUninstall then
  begin
    if InTrial then
      StopRemoval(CustomMessage('Trial'));
    if not FileExists(Installed('{#Program}')) and
       (RegValueExists(HKCU, 'Software\Tsuta Win\Components', 'State') or
        RegKeyExists(HKLM, 'Software\Tsuta Win\Components\Packages')) then
      StopRemoval(CustomMessage('CannotRestore'));
    if not CloseBoth then
      StopRemoval(CustomMessage('Busy'));
    Log('Waiting for the installed programs to be released');
    if not ReadyToRemove then
      StopRemoval(CustomMessage('Busy'));
    if not Ask('{#Trellis}', '--forget') then
      StopRemoval(CustomMessage('CannotRestore'));
    if not Ask('{#Program}', '--forget') then
      StopRemoval(CustomMessage('CannotRestore'));
    if StillAssigned('Directory\shell\Tsuta.Trellis\command') or
       StillAssigned('Drive\shell\Tsuta.Trellis\command') or
       StillAssigned('CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command') then
      StopRemoval(CustomMessage('CannotRestore'));
    ForgetStartup('Tsuta Trellis', '{#Trellis}', ' --tray');
    ForgetStartup('{#Name}', '{#Program}', '');
    { The component journal was still present when --forget restored the last file handler. }
    RegDeleteKeyIfEmpty(HKCU, 'Software\Tsuta Win\Components');
    RegDeleteKeyIfEmpty(HKCU, 'Software\Tsuta Win');
  end;
  if (Step = usPostUninstall) and not UninstallSilent then
  begin
    WinData := ExpandConstant('{localappdata}\{#Name}');
    TrellisData := ExpandConstant('{userappdata}\Tsuta Trellis');
    if (DirExists(WinData) or DirExists(TrellisData)) and
       (MsgBox(CustomMessage('RemoveSettings'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES) then
    begin
      RemoveWinData(WinData);
      DelTree(TrellisData, True, True, True);
    end;
  end;
end;
