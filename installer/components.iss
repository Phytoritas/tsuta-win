; Optional, self-contained administrator package. Never copy binaries or use paths supplied by a client.
#define Program "tsuta-win.exe"
#define Tools "tsuta-tools.exe"

[Setup]
AppName=Tsuta Win
AppVersion={#Version}
AppPublisher=Phytoritas
VersionInfoVersion={#Version}
SetupArchitecture=x64
MinVersion=10.0.19041
PrivilegesRequired=admin
CreateAppDir=no
Uninstallable=no
CreateUninstallRegKey=no
UsePreviousLanguage=no
DisableWelcomePage=yes
DisableReadyPage=yes
DisableFinishedPage=yes
CloseApplications=no
SetupMutex=Global\TsutaWin.ComponentSetup
SetupIconFile=..\crates\win\icon\tsuta-win.ico
OutputDir=..\target\release
OutputBaseFilename=tsuta-components
Compression=lzma2/fast
SolidCompression=yes

[Files]
Source: "..\target\release\{#Program}"; DestDir: "{code:Destination}"; Flags: ignoreversion; Check: NeedFile('{#Program}', '{#WinHash}')
Source: "..\target\release\{#Tools}"; DestDir: "{code:Destination}"; Flags: ignoreversion; Check: NeedFile('{#Tools}', '{#ToolsHash}')

[Code]
const
  Packages = 'Software\Tsuta Win\Components\Packages';
  ReparsePoint = $400;
var
  Owner, Parts, Root, Account, Bundle: String;

function Attributes(Filename: String): LongWord;
  external 'GetFileAttributesW@kernel32.dll stdcall';

function DeleteCopy(Filename: String): Integer;
  external 'DeleteFileW@kernel32.dll stdcall';

function DeleteFolder(Path: String): Integer;
  external 'RemoveDirectoryW@kernel32.dll stdcall';

function Link(Path: String): Boolean;
var
  Bits: LongWord;
begin
  Bits := Attributes(Path);
  Result := (Bits <> $FFFFFFFF) and ((Bits and ReparsePoint) <> 0);
end;

function HashName(Value: String): Boolean;
var
  I: Integer;
begin
  Result := Length(Value) = 64;
  for I := 1 to Length(Value) do
    if Pos(Value[I], '0123456789ABCDEFabcdef') = 0 then
      Result := False;
end;

function InitializeSetup: Boolean;
var
  I, Number: Integer;
begin
  Result := False;
  Owner := ExpandConstant('{param:OWNER|}');
  Parts := ExpandConstant('{param:PARTS|}');
  if (Copy(Owner, 1, 4) <> 'S-1-') or (Length(Owner) > 184) then Exit;
  for I := 5 to Length(Owner) do
    if Pos(Owner[I], '0123456789-') = 0 then Exit;
  Number := StrToIntDef(Parts, -1);
  if (Number < 0) or (Number > 2046) or (Number mod 2 <> 0) or (IntToStr(Number) <> Parts) then Exit;
  Root := ExpandConstant('{commonpf}\Tsuta Win\Components');
  Account := Root + '\' + Owner;
  Bundle := Account + '\{#Bundle}';
  if Link(ExtractFileDir(Root)) or Link(Root) or Link(Account) or Link(Bundle) then Exit;
  if Link(Bundle + '\{#Program}') or Link(Bundle + '\{#Tools}') then Exit;
  Result := HashName('{#Bundle}');
end;

function Destination(Param: String): String;
begin
  Result := Bundle;
end;

function Verified(Path, Hash: String): Boolean;
begin
  Result := FileExists(Path) and not Link(Path) and (CompareText(GetSHA256OfFile(Path), Hash) = 0);
end;

function NeedFile(Name, Hash: String): Boolean;
begin
  Result := not Verified(Bundle + '\' + Name, Hash);
end;

function ReleasePath(Path: String; Folder: Boolean): Boolean;
var
  Attempt, Code: Integer;
  Deleting: Boolean;
begin
  { The task can be gone before Windows releases the program and its working directory. }
  Result := False;
  Deleting := False;
  for Attempt := 1 to 150 do
  begin
    if not Deleting then
    begin
      if Link(Path) then
      begin
        Log('Refusing to remove a link: ' + Path);
        Exit;
      end;
      if Folder then
        Deleting := DeleteFolder(Path) <> 0
      else
        Deleting := DeleteCopy(Path) <> 0;
    end;
    { A successful delete can be pending until the last handle closes. Do not delete twice. }
    if Deleting then
    begin
      if Attributes(Path) <> $FFFFFFFF then
      begin
        if (Attempt = 1) or (Attempt = 150) then Log('Waiting for deletion: ' + Path);
        Sleep(100);
        Continue;
      end;
    end;
    Code := DLLGetLastError;
    { Never remove somebody else's files, including a second account's installation. }
    if Folder and (Code = 145) then
    begin
      Log('Keeping nonempty folder: ' + Path);
      Result := True;
      Exit;
    end;
    if (Code = 2) or (Code = 3) then
    begin
      Result := True;
      Exit;
    end;
    if (Attempt = 1) or (Attempt = 150) then
      Log('Removing ' + Path + ': ' + IntToStr(Code) + ' ' + SysErrorMessage(Code));
    if (Code <> 5) and (Code <> 32) and (Code <> 33) then Exit;
    { An open editor may still be using this older bundle. Never close the
      document. The next update or removal retries cleanup for this account. }
    if (Parts <> '0') and (CompareText(ExtractFileName(Path), '{#Tools}') = 0) and (Attempt >= 10) then
    begin
      Log('Deferring cleanup of the previous tool until it is closed.');
      Exit;
    end;
    Sleep(100);
  end;
end;

function ReleaseOlder: Boolean;
var
  Found: TFindRec;
  Folder: String;
begin
  Result := True;
  if FindFirst(Account + '\*', Found) then
  try
    repeat
      Folder := Account + '\' + Found.Name;
      if HashName(Found.Name) and not Link(Folder) and
         ((Parts = '0') or (CompareText(Folder, Bundle) <> 0)) then
      begin
        if not ReleasePath(Folder + '\{#Program}', False) then Result := False;
        if not ReleasePath(Folder + '\{#Tools}', False) then Result := False;
        ReleasePath(Folder, True);
      end;
    until not FindNext(Found);
  finally
    FindClose(Found);
  end;
end;

procedure CurStepChanged(Step: TSetupStep);
var
  Code: Integer;
  Complete: Boolean;
begin
  if Step = ssInstall then
  begin
    { Also gates cleanup after a power failure between installing files and applying switches. }
    if not RegWriteStringValue(HKLM, Packages, Owner, 'Tsuta Win') then Abort;
  end;
  if Step <> ssPostInstall then Exit;
  if NeedFile('{#Program}', '{#WinHash}') or NeedFile('{#Tools}', '{#ToolsHash}') then Abort;
  Log('Applying Windows components ' + Parts);
  if not ExecAndLogOutput(Bundle + '\{#Program}', '--apply-components ' + Owner + ' ' + Parts,
                          Bundle, SW_HIDE, ewWaitUntilTerminated, Code, nil) then
  begin
    Log('Cannot start the protected program: ' + SysErrorMessage(Code));
    Abort;
  end;
  Log('Applying Windows components returned ' + IntToStr(Code));
  if Code <> 0 then Abort;
  Complete := ReleaseOlder;
  if Parts = '0' then
  begin
    if not Complete then Abort;
    ReleasePath(Account, True);
    ReleasePath(Root, True);
    ReleasePath(ExtractFileDir(Root), True);
    if not RegDeleteValue(HKLM, Packages, Owner) then
    begin
      Log('Could not clear the component package registration');
      Abort;
    end;
    RegDeleteKeyIfEmpty(HKLM, Packages);
    RegDeleteKeyIfEmpty(HKLM, 'Software\Tsuta Win\Components');
    RegDeleteKeyIfEmpty(HKLM, 'Software\Tsuta Win');
  end;
end;
