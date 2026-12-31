; Builds Reclip-Setup.exe with Inno Setup 6. Release.ps1 runs this after it has
; checked the programs. It installs for the current user without an
; administrator prompt. Installed copies run it again, silently, to update.
#ifndef Version
  #error Run this through tools\Release.ps1
#endif

#define Instance "Local\Reclip.Desktop.v1"

[Setup]
; Installed copies look for this in the registry. Never change it. See
; crates\recorder\src\updates\install.rs.
AppId={{0EA7B4DD-1054-4876-8240-5C0DD2946726}
AppName=Reclip
AppVersion={#Version}
AppVerName=Reclip {#Version}
AppPublisher=ihyajb
AppPublisherURL=https://github.com/ihyajb/reclip
AppSupportURL=https://github.com/ihyajb/reclip/issues
AppUpdatesURL=https://github.com/ihyajb/reclip/releases
VersionInfoVersion={#Numeric}
VersionInfoProductTextVersion={#Version}
VersionInfoDescription=Reclip setup
PrivilegesRequired=lowest
DefaultDirName={autopf}\Reclip
; Updates need a folder the user can write to, so there is nothing to choose.
DisableDirPage=yes
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.22000
; Reclip closes itself below, after finishing any save.
CloseApplications=no
SourceDir={#Stage}
OutputDir={#Output}
OutputBaseFilename=Reclip-Setup
SetupIconFile={#Icon}
UninstallDisplayIcon={app}\reclip.exe
UninstallDisplayName=Reclip
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern dynamic

[Tasks]
Name: desktopicon; Description: "Add a desktop shortcut"; Flags: unchecked

[Files]
Source: "reclip.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "reclip-gallery.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "*.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Reclip"; Filename: "{app}\reclip.exe"
Name: "{autodesktop}\Reclip"; Filename: "{app}\reclip.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\reclip.exe"; Description: "Open Reclip"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; A downloaded update. Settings and clips stay.
Type: filesandordirs; Name: "{localappdata}\Reclip\update"

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

function InUse(const Path: String): Boolean;
var
  Stream: TFileStream;
begin
  Result := False;
  if FileExists(Path) then
    try
      Stream := TFileStream.Create(Path, fmOpenReadWrite or fmShareExclusive);
      Stream.Free;
    except
      Result := True;
    end;
end;

function Running: Boolean;
begin
  Result := CheckForMutexes('{#Instance}') or InUse(ExpandConstant('{app}\reclip.exe'))
    or InUse(ExpandConstant('{app}\reclip-gallery.exe'));
end;

{ Ask any running copy to quit, wherever it is. It finishes saves and exports first. }
function QuitReclip(const Path: String): Boolean;
var
  Code, Waited: Integer;
begin
  if CheckForMutexes('{#Instance}') then
    Exec(Path, '--exit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Waited := 0;
  while Running and (Waited < 60000) do
  begin
    Sleep(200);
    Waited := Waited + 200;
  end;
  Result := not Running;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not Running then
    Exit;
  if SuppressibleMsgBox('Reclip is open. Setup will close it now, even if it is recording.' + #13#10#13#10 +
    'Save any replay you want to keep first.', mbConfirmation, MB_OKCANCEL, IDOK) <> IDOK then
  begin
    Result := 'Reclip is still open.';
    Exit;
  end;
  ExtractTemporaryFile('reclip.exe');
  if not QuitReclip(ExpandConstant('{tmp}\reclip.exe')) then
    Result := 'Reclip did not close. Quit it from the tray and try again.';
end;

function StartupCommand: String;
begin
  Result := '"' + ExpandConstant('{app}\reclip.exe') + '" --tray';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Entry: String;
begin
  { Someone who starts a portable copy with Windows wants this one instead. }
  if (CurStep = ssPostInstall) and RegQueryStringValue(HKCU, RunKey, 'Reclip', Entry)
    and (Pos('\reclip.exe" --tray', Lowercase(Entry)) > 0)
    and (CompareText(Entry, StartupCommand) <> 0) then
    RegWriteStringValue(HKCU, RunKey, 'Reclip', StartupCommand);
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
  if Running then
  begin
    Result := SuppressibleMsgBox('Reclip is open. Uninstalling closes it now, even if it is recording.',
      mbConfirmation, MB_OKCANCEL, IDOK) = IDOK;
    if Result and not QuitReclip(ExpandConstant('{app}\reclip.exe')) then
    begin
      SuppressibleMsgBox('Reclip did not close. Quit it from the tray and try again.', mbError, MB_OK, IDOK);
      Result := False;
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Entry: String;
begin
  if (CurUninstallStep = usUninstall) and RegQueryStringValue(HKCU, RunKey, 'Reclip', Entry)
    and (CompareText(Entry, StartupCommand) = 0) then
    RegDeleteValue(HKCU, RunKey, 'Reclip');
end;
