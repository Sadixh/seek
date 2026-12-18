; Seek installer (Inno Setup 6.3 or later).
;
; Per-user installation: no administrator rights are requested or needed.
; Build with:  iscc /DAppVersion=0.1.0 installer\seek.iss
; (scripts\package.ps1 does this after building and testing.)
;
; Code signing is prepared but off. To sign, define a sign tool named
; "seeksign" in the Inno Setup IDE (Tools > Configure Sign Tools) or with
; iscc /Sseeksign="signtool sign /fd SHA256 /tr <timestamp-url> /td SHA256 /f <cert.pfx> /p <password> $f"
; and build with /DSign. Never commit certificates or passwords.

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#define AppName "Seek"
#define AppExe "seek.exe"
#define Root ".."

[Setup]
AppId={{8C3E5D2A-6B1F-4E7A-9D2C-5F4A1B7E3C90}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Seek contributors
AppCopyright=Copyright (c) 2026 Seek contributors
VersionInfoVersion={#AppVersion}
VersionInfoDescription={#AppName} setup
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
WizardStyle=modern
SetupIconFile={#Root}\assets\seek.ico
WizardImageFile={#Root}\assets\wizard-large-100.bmp,{#Root}\assets\wizard-large-150.bmp,{#Root}\assets\wizard-large-200.bmp
WizardSmallImageFile={#Root}\assets\wizard-small-100.bmp,{#Root}\assets\wizard-small-150.bmp,{#Root}\assets\wizard-small-200.bmp
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
OutputDir={#Root}\dist
OutputBaseFilename=Seek-{#AppVersion}-setup-x64
Compression=lzma2/max
SolidCompression=yes
CloseApplications=no
RestartApplications=no
#ifdef Sign
SignTool=seeksign
SignedUninstaller=yes
#endif

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "autostart"; Description: "Start Seek when I sign in to Windows"; GroupDescription: "Options:"
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Options:"; Flags: unchecked

[Files]
Source: "{#Root}\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Root}\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; Comment: "Find anything. Instantly."
Name: "{userdesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
; Same value Seek writes itself (Settings > General), so the app and the
; installer agree. Removed on uninstall.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Seek"; ValueData: """{app}\{#AppExe}"" --background"; Tasks: autostart; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#AppExe}"; Description: "Start Seek now"; Flags: nowait postinstall skipifsilent

[Code]
procedure StopRunningSeek();
var
  Exe: String;
  Code: Integer;
begin
  Exe := ExpandConstant('{app}\{#AppExe}');
  if FileExists(Exe) then
  begin
    { Asks the running copy to save and exit; returns when it has. }
    Exec(Exe, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
    Sleep(400);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunningSeek();
  Result := '';
end;

function InitializeUninstall(): Boolean;
begin
  StopRunningSeek();
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Value, DataDir: String;
begin
  if CurUninstallStep = usUninstall then
  begin
    { Seek may have registered itself at sign-in from its own settings. }
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Seek', Value) then
      if Pos(Lowercase(ExpandConstant('{app}\{#AppExe}')), Lowercase(Value)) > 0 then
        RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Seek');
  end;
  if CurUninstallStep = usPostUninstall then
  begin
    DataDir := ExpandConstant('{localappdata}\Seek');
    if DirExists(DataDir) and not UninstallSilent() then
      if MsgBox('Also delete Seek''s settings, search history and file index?' + #13#10 + #13#10 + DataDir,
                mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(DataDir, True, True, True);
  end;
end;
