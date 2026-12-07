; mdmix installer (Inno Setup 6, Unicode). Built by tools/setup.ps1, which passes:
;   /DAppVersion=<g6-gui crate version>  /DBinDir=<dir holding g6.exe and g6-gui.exe>  /DOutDir=<output dir>
;   /DLicensesFile=<THIRD-PARTY-LICENSES.txt>
; Compile by hand: ISCC /DAppVersion=0.1.0 /DBinDir=..\rust\target\x86_64-pc-windows-msvc\release installer\mdmix.iss
;
; Start with Windows: the same value the app's own "Start with Windows" setting writes, so both agree:
;   HKCU\Software\Microsoft\Windows\CurrentVersion\Run  "mdmix G6" = "\"<exe>\" --tray"
; It is written to HKCU even in an all-users (admin) install, on purpose: the app's setting can only change HKCU,
; and an HKLM value would start mdmix for every user with no way to turn it off from the app. In admin mode it is
; therefore the installing admin's account that gets it. Setup and the uninstaller remove the value only while it
; points at this install's g6-gui.exe (RunValueIsOurs), so a value for another copy is left alone.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef BinDir
  #define BinDir "..\rust\target\x86_64-pc-windows-msvc\release"
#endif
#ifndef OutDir
  #define OutDir "..\dist"
#endif
; VersionInfoVersion takes only numbers: cut a pre-release or build suffix (0.2.0-alpha.1 -> 0.2.0).
#define NumVer AppVersion
#if Pos("-", NumVer) > 0
  #define NumVer Copy(NumVer, 1, Pos("-", NumVer) - 1)
#endif
#if Pos("+", NumVer) > 0
  #define NumVer Copy(NumVer, 1, Pos("+", NumVer) - 1)
#endif
#define AppName "mdmix"
#define AppExe "g6-gui.exe"
#define RunValue "mdmix G6"
; The GUI holds the toolkit's single-instance mutex (mdshared_app::single_mutex, id mdmix-g6-gui), which is
; session-local; mdmix-g6-gui is the name versions up to 0.5.0 held, for an upgrade over one that runs.
#define AppMutexes "Local\mdshared-single.mdmix-g6-gui.mutex,mdmix-g6-gui"
; Icon from the tray branch (f/sbc-windows); without it Setup keeps Inno's default icon.
#define IconFile AddBackslash(SourcePath) + "..\rust\g6-gui\assets\mdmix.ico"

[Setup]
AppId={{E6987463-1EB4-4632-8AD3-F59A4EEA153F}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=Kaan88
AppPublisherURL=https://github.com/Kaan88/mdmix
AppSupportURL=https://github.com/Kaan88/mdmix/issues
AppUpdatesURL=https://github.com/Kaan88/mdmix/releases
VersionInfoVersion={#NumVer}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\LICENSE
#if FileExists(IconFile)
SetupIconFile={#IconFile}
#else
  #pragma message "mdmix.ico not found (rust/g6-gui/assets/mdmix.ico); Setup uses the default icon"
#endif
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
AppMutex={#AppMutexes}
CloseApplications=yes
RestartApplications=no
ChangesEnvironment=yes
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
OutputDir={#OutDir}
OutputBaseFilename=mdmix-{#AppVersion}-windows-x64-setup

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked
Name: "autostart"; Description: "Start mdmix with Windows (in the tray)"; Flags: unchecked
Name: "addtopath"; Description: "Add the g6 command-line tool to PATH"; Flags: unchecked

[Files]
Source: "{#BinDir}\g6-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\g6.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
#ifdef LicensesFile
  #if FileExists(LicensesFile)
Source: "{#LicensesFile}"; DestDir: "{app}"; DestName: "THIRD-PARTY-LICENSES.txt"; Flags: ignoreversion
  #else
    #error LicensesFile not found
  #endif
#else
  #pragma message "No /DLicensesFile: THIRD-PARTY-LICENSES.txt is not shipped (tools/setup.ps1 always passes it)"
#endif

[InstallDelete]
; A reinstall with the desktop shortcut unticked removes the one an earlier install made.
Type: files; Name: "{autodesktop}\{#AppName}.lnk"; Tasks: not desktopicon

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#RunValue}"; \
  ValueData: """{app}\{#AppExe}"" --tray"; Tasks: autostart

[Run]
Filename: "{app}\{#AppExe}"; Description: "Launch {#AppName}"; Flags: nowait postinstall skipifsilent

[Code]
const RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

// True if the HKCU Run value "mdmix G6" starts Exe (the path in quotes, compared case-insensitively).
function RunValueIsOurs(const Exe: String): Boolean;
var V: String; P: Integer;
begin
  Result := False;
  if not RegQueryStringValue(HKEY_CURRENT_USER, RunKey, '{#RunValue}', V) then exit;
  V := Trim(V);
  if Copy(V, 1, 1) = '"' then begin
    Delete(V, 1, 1);
    P := Pos('"', V);
    if P = 0 then exit;
    V := Copy(V, 1, P - 1);
  end else begin
    P := Pos(' ', V);
    if P > 0 then V := Copy(V, 1, P - 1);
  end;
  Result := CompareText(V, Exe) = 0;
end;

// Deletes the Run value, set by Setup or by the app's own setting, if it starts this install's exe.
procedure RemoveOurRunValue;
begin
  if RunValueIsOurs(ExpandConstant('{app}\{#AppExe}')) then
    if not RegDeleteValue(HKEY_CURRENT_USER, RunKey, '{#RunValue}') then
      Log('Could not delete the Run value {#RunValue}');
end;

// A running tray app holds g6-gui.exe open: ask the user to quit it first. Silent: abort and log.
function InitializeUninstall: Boolean;
begin
  Result := True;
  while CheckForMutexes('{#AppMutexes}') do begin
    if UninstallSilent then begin
      Log('mdmix is running; uninstall aborted. Quit mdmix and run the uninstaller again.');
      Result := False;
      exit;
    end;
    if MsgBox('mdmix is running. Quit it (tray icon, Quit), then click Retry.', mbError, MB_RETRYCANCEL) <> IDRETRY then begin
      Result := False;
      exit;
    end;
  end;
end;

// Upgrade: if the app's own setting (or an earlier Setup) has mdmix starting with Windows, keep the task ticked.
procedure InitializeWizard;
begin
  if WizardForm.PrevAppDir <> '' then
    if RunValueIsOurs(AddBackslash(WizardForm.PrevAppDir) + '{#AppExe}') then
      WizardSelectTasks('autostart');
end;

// PATH: the user's PATH (HKCU\Environment) in a per-user install, the machine PATH in an all-users one.
function PathRoot: Integer;
begin
  if IsAdminInstallMode then Result := HKEY_LOCAL_MACHINE else Result := HKEY_CURRENT_USER;
end;

function PathKey: String;
begin
  if IsAdminInstallMode then
    Result := 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment'
  else
    Result := 'Environment';
end;

function PathHas(const Paths, Dir: String): Boolean;
begin
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Paths) + ';') > 0;
end;

procedure AddToPath(const Dir: String);
var Paths: String;
begin
  if not RegQueryStringValue(PathRoot, PathKey, 'Path', Paths) then begin
    // A Path that exists but cannot be read as a string must not be overwritten.
    if RegValueExists(PathRoot, PathKey, 'Path') then begin
      Log('PATH not changed: the Path value exists but could not be read');
      exit;
    end;
    Paths := '';
  end;
  if PathHas(Paths, Dir) then exit;
  if (Paths <> '') and (Copy(Paths, Length(Paths), 1) <> ';') then Paths := Paths + ';';
  RegWriteExpandStringValue(PathRoot, PathKey, 'Path', Paths + Dir);
end;

procedure RemoveFromPath(const Dir: String);
var Paths, Rest, Part, NewPaths: String; P: Integer;
begin
  if not RegQueryStringValue(PathRoot, PathKey, 'Path', Paths) then exit;
  if not PathHas(Paths, Dir) then exit;
  Rest := Paths + ';';
  NewPaths := '';
  while Rest <> '' do begin
    P := Pos(';', Rest);
    Part := Copy(Rest, 1, P - 1);
    Rest := Copy(Rest, P + 1, Length(Rest));
    if (Part <> '') and (CompareText(Part, Dir) <> 0) then begin
      if NewPaths <> '' then NewPaths := NewPaths + ';';
      NewPaths := NewPaths + Part;
    end;
  end;
  if NewPaths = '' then begin
    if not RegDeleteValue(PathRoot, PathKey, 'Path') then Log('Could not delete the empty Path value');
  end else
    RegWriteExpandStringValue(PathRoot, PathKey, 'Path', NewPaths);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then begin
    // A folder with ';' in its name cannot be a PATH entry.
    if Pos(';', ExpandConstant('{app}')) > 0 then
      Log('PATH not changed: the install folder contains a semicolon')
    else if WizardIsTaskSelected('addtopath') then AddToPath(ExpandConstant('{app}'))
    else RemoveFromPath(ExpandConstant('{app}'));
    if not WizardIsTaskSelected('autostart') then RemoveOurRunValue;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var Data: String;
begin
  if CurUninstallStep = usUninstall then begin
    RemoveFromPath(ExpandConstant('{app}'));
    RemoveOurRunValue;
  end;
  if CurUninstallStep = usPostUninstall then begin
    // Settings, status cache and log. Kept unless the user says otherwise (silent uninstall keeps them).
    Data := ExpandConstant('{localappdata}\g6-gui');
    if DirExists(Data) and not UninstallSilent then
      if MsgBox('Also delete your mdmix settings and log?' #13#10 + Data, mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(Data, True, True, True);
  end;
end;
