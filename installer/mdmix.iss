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
; points at this install's g6-gui.exe (RunValueIsOurs), or the one it was upgraded from, so a value for another copy
; is left alone.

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
; The installed and portable apps register this toast ID on first use, for the current user.
#define ToastId "Kaan88.mdmix"
; Setup's own record of the PATH entry it added (see UpdatePath), in HKCU or HKLM like the Path it describes.
#define OwnKey "Software\mdmix\Setup"
#define OwnValue "PathAdded"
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

[UninstallDelete]
Type: files; Name: "{app}\.mdmix-update-test-*"
; The app checks ownership of retired and staged copies itself.
Type: files; Name: "{app}\g6-gui.exe.lck"
Type: dirifempty; Name: "{app}"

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
// Where Task Manager's Startup apps keeps that the user turned a Run value off (its first byte is odd).
const ApprovedKey = 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run';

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

// True if the user turned the Run value off in Task Manager.
function RunValueTurnedOff: Boolean;
var Data: AnsiString;
begin
  Result := RegQueryBinaryValue(HKEY_CURRENT_USER, ApprovedKey, '{#RunValue}', Data);
  if Result then Result := Length(Data) > 0;
  if Result then Result := Ord(Data[1]) mod 2 = 1;
end;

// Forgets what Task Manager kept about the Run value, while that value starts the exe in Dir.
procedure ForgetApprovalOf(const Dir: String);
begin
  if RunValueIsOurs(AddBackslash(Dir) + '{#AppExe}') then
    if RegValueExists(HKEY_CURRENT_USER, ApprovedKey, '{#RunValue}') then
      if not RegDeleteValue(HKEY_CURRENT_USER, ApprovedKey, '{#RunValue}') then
        Log('Could not delete the StartupApproved value {#RunValue}');
end;

// Deletes the Run value, set by Setup or by the app's own setting, if it starts the exe in Dir, and Task Manager's
// note about it.
procedure RemoveRunValueOf(const Dir: String);
begin
  if RunValueIsOurs(AddBackslash(Dir) + '{#AppExe}') then begin
    ForgetApprovalOf(Dir);
    if not RegDeleteValue(HKEY_CURRENT_USER, RunKey, '{#RunValue}') then
      Log('Could not delete the Run value {#RunValue}');
  end;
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

// True if the command line has /Name=... (also with nothing after the =).
function ParamGiven(const Name: String): Boolean;
begin
  Result := ExpandConstant('{param:' + Name + '|*none*}') <> '*none*';
end;

// True if /MERGETASKS names the task Name, to tick it ("name", "*name") or to untick it ("!name").
function MergeTaskGiven(const Name: String): Boolean;
var List, Part: String; P: Integer;
begin
  Result := False;
  List := ExpandConstant('{param:MERGETASKS|}') + ',';
  while (List <> '') and not Result do begin
    P := Pos(',', List);
    Part := Trim(Copy(List, 1, P - 1));
    Delete(List, 1, P);
    if (Copy(Part, 1, 1) = '!') or (Copy(Part, 1, 1) = '*') then Delete(Part, 1, 1);
    Result := CompareText(Trim(Part), Name) = 0;
  end;
end;

// Upgrade: the start task says what is so now: ticked if mdmix starts with Windows, by its own setting or an earlier
// Setup; else unticked, whether the user turned it off in mdmix (the Run value is gone, or another copy's) or in
// Task Manager. Otherwise the tick Setup remembers from the last time (UsePreviousTasks) would turn it on again.
// A task list on the command line (/TASKS), or in a file it names, stays as it is. /MERGETASKS only changes the tasks it
// names, so it counts when this one is among them. A first install isn't touched.
// Done once, as the tasks page comes up (in a silent setup too): before that, in InitializeWizard, the list is still
// empty and WizardSelectTasks does nothing.
var StartTaskSet: Boolean;

procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID <> wpSelectTasks) or StartTaskSet then exit;
  StartTaskSet := True;
  if WizardForm.PrevAppDir = '' then exit;
  if ParamGiven('TASKS') or MergeTaskGiven('autostart') or ParamGiven('LOADINF') then exit;
  if RunValueIsOurs(AddBackslash(WizardForm.PrevAppDir) + '{#AppExe}') and not RunValueTurnedOff then
    WizardSelectTasks('autostart')
  else
    WizardSelectTasks('!autostart');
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

// True if Dir was appended to the Path value; False if it was there already or Path could not be read.
function AddToPath(const Dir: String): Boolean;
var Paths: String;
begin
  Result := False;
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
  Result := RegWriteExpandStringValue(PathRoot, PathKey, 'Path', Paths + Dir);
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

// PATH ownership. Setup records in PathRoot\{#OwnKey}, value {#OwnValue}, the folder it appended to PATH
// itself, or '' when the PATH entry (if any) is not its own: an entry the user or another program made is never
// removed. The record sits in the same root as the Path it describes, so a per-user and an all-users install
// keep separate records. Versions up to 0.6.0 added PATH without a record: with no record at all (the value is
// missing, not ''), an entry that equals the install folder is taken as theirs, but only on an upgrade (a
// previous install exists) or on uninstall, and only if that install had the "addtopath" task selected (Inno's
// "Inno Setup: Selected Tasks" in the uninstall key); a fresh install never removes an entry it did not add.
// The legacy rule applies only to the previous install folder (PrevAppDir). On an upgrade into another folder,
// that folder's entry is removed and the new folder counts as ours only if AddToPath appends it now.
// Accepted limit: AddToPath in versions up to 0.6.0 skipped a folder already in PATH, so a selected "addtopath" task does not
// prove that Setup added the entry; with no record, a user's own entry for that folder can be taken as ours
// and later removed. This cannot be told apart without a record, so the heuristic is kept.
var LegacyPathTask: Boolean;   // read at ssInstall, before Setup rewrites the uninstall key

function PrevHadPathTask: Boolean;
var Tasks: String;
begin
  Result := RegQueryStringValue(PathRoot,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\{E6987463-1EB4-4632-8AD3-F59A4EEA153F}_is1',
    'Inno Setup: Selected Tasks', Tasks)
    and (Pos(',addtopath,', ',' + Lowercase(Tasks) + ',') > 0);
end;

function PathRecord(var Dir: String): Boolean;
begin
  Result := RegQueryStringValue(PathRoot, '{#OwnKey}', '{#OwnValue}', Dir);
end;

function PathIsOurs(const Dir: String; Legacy: Boolean): Boolean;
var Rec: String;
begin
  if PathRecord(Rec) then Result := (Rec <> '') and (CompareText(Rec, Dir) = 0)
  else Result := Legacy;
end;

procedure SetPathRecord(const Dir: String);
begin
  if not RegWriteStringValue(PathRoot, '{#OwnKey}', '{#OwnValue}', Dir) then Log('Could not record PATH ownership');
end;

procedure DropPathRecord;
begin
  RegDeleteValue(PathRoot, '{#OwnKey}', '{#OwnValue}');
  RegDeleteKeyIfEmpty(PathRoot, '{#OwnKey}');
  RegDeleteKeyIfEmpty(PathRoot, RemoveBackslash(ExtractFilePath('{#OwnKey}')));
end;

// Removes the PATH entry of an earlier install of ours in another folder; True if Dir's own entry is ours.
function DropOldPath(const Dir: String): Boolean;
var Rec, Prev: String; Ours: Boolean;
begin
  Ours := False;
  if PathRecord(Rec) then begin
    // An upgrade into another folder: the entry Setup added for the old folder goes.
    if (Rec <> '') and (CompareText(Rec, Dir) <> 0) then RemoveFromPath(Rec);
    Ours := (Rec <> '') and (CompareText(Rec, Dir) = 0);
  end else begin
    // No record (0.6.0 or earlier): the legacy rule covers the previous install folder only.
    Prev := RemoveBackslash(WizardForm.PrevAppDir);
    if (Prev <> '') and LegacyPathTask then begin
      if CompareText(Prev, Dir) = 0 then Ours := True
      else RemoveFromPath(Prev);   // moved: the old folder's entry goes; Dir is ours only if added below
    end;
  end;
  Result := Ours;
end;

procedure UpdatePath(const Dir: String);
var Ours: Boolean;
begin
  Ours := DropOldPath(Dir);
  if WizardIsTaskSelected('addtopath') then begin
    if AddToPath(Dir) then SetPathRecord(Dir)
    else if Ours then SetPathRecord(Dir)   // already there from an earlier install of ours: still ours
    else SetPathRecord('');                // already there, put by someone else (or Path unreadable)
  end else begin
    if Ours then RemoveFromPath(Dir);
    SetPathRecord('');
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then LegacyPathTask := PrevHadPathTask;
  if CurStep = ssPostInstall then begin
    // A folder with ';' in its name cannot be a PATH entry.
    // An earlier install's entry still goes, and nothing is recorded as ours.
    if Pos(';', ExpandConstant('{app}')) > 0 then begin
      Log('PATH entry not added: the install folder contains a semicolon');
      DropOldPath(ExpandConstant('{app}'));
      SetPathRecord('');
    end else UpdatePath(ExpandConstant('{app}'));
    // Ticked, the Run value is written already; a "turned off" from before must not outlive that choice.
    if WizardIsTaskSelected('autostart') then ForgetApprovalOf(ExpandConstant('{app}'))
    else begin
      RemoveRunValueOf(ExpandConstant('{app}'));
      // An upgrade into another folder: the old folder's value goes too, while it is that one's.
      if WizardForm.PrevAppDir <> '' then RemoveRunValueOf(WizardForm.PrevAppDir);
    end;
  end;
end;

function DataAttributes(const Path: String): Cardinal;
  external 'GetFileAttributesW@kernel32.dll stdcall';

function IsDigits(const Text: String): Boolean;
var I: Integer;
begin
  Result := False;
  if Text = '' then exit;
  for I := 1 to Length(Text) do
    if (Text[I] < '0') or (Text[I] > '9') then exit;
  Result := True;
end;

function PeelNumericExtension(var Stem: String): Boolean;
var Extension: String;
begin
  Extension := ExtractFileExt(Stem);
  Result := IsDigits(Copy(Extension, 2, Length(Extension)));
  if Result then Stem := ChangeFileExt(Stem, '');
end;

function IsDataTemporary(const Name: String): Boolean;
var Stem: String;
begin
  Result := False;
  if ExtractFileExt(Name) <> '.tmp' then exit;
  Stem := ChangeFileExt(Name, '');
  if not PeelNumericExtension(Stem) then exit;
  // The updater writes update-files.<pid>.tmp. Both atomic writers use <file>.<pid>.<counter>.tmp.
  if Stem = 'update-files' then begin
    Result := True;
    exit;
  end;
  if not PeelNumericExtension(Stem) then exit;
  Result := Pos('|' + Stem + '|',
    '|settings.ini|status-cache.json|lighting.txt|output-memory.txt|muted-for-switch.txt|notification-icon.png|') > 0;
end;

procedure DeleteMdmixData(const Data: String);
var Entry: TFindRec; Name, Dir: String; Attributes: Cardinal;
begin
  // Refuse a junction or symlink in place of the data directory. Never descend into any subdirectory.
  Attributes := DataAttributes(Data);
  if (Attributes and ($400 or $10)) <> $10 then exit;
  Dir := AddBackslash(Data);
  if FindFirst(Dir + '*', Entry) then begin
    try
      repeat
        Name := Lowercase(Entry.Name);
        if (Entry.Attributes and ($400 or $10)) = 0 then
          if (Pos('|' + Name + '|', '|settings.ini|lighting.txt|output-memory.txt|output-memory.txt.lock|' +
            'status-cache.json|g6-gui.log|g6-gui.old.log|update-files.txt|muted-for-switch.txt|notification-icon.png|') > 0)
            or IsDataTemporary(Name) then
            DeleteFile(Dir + Entry.Name);
      until not FindNext(Entry);
    finally
      FindClose(Entry);
    end;
  end;
  // RemoveDir takes empty folders only: a saved profile, or any other file, keeps its folder.
  RemoveDir(Dir + 'profiles');
  RemoveDir(Data);
end;

procedure DeleteCliToggle;
var Dir, Path: String; Text: AnsiString;
begin
  // g6-cli uses this order and stores its toggle fallback separately from the settings.
  Dir := GetEnv('TMPDIR');
  if not DirExists(Dir) then Dir := GetEnv('TEMP');
  if not DirExists(Dir) then Dir := GetEnv('TMP');
  if not DirExists(Dir) then Dir := ExpandConstant('{localappdata}\Temp');
  if (DataAttributes(Dir) and ($400 or $10)) <> $10 then exit;
  Path := AddBackslash(Dir) + 'g6-cli-toggle-state';
  if (DataAttributes(Path) and ($400 or $10)) = 0 then
    if LoadStringFromFile(Path, Text) and ((Text = 'Speakers') or (Text = 'Headphones')) then
      DeleteFile(Path);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var Data: String;
begin
  if CurUninstallStep = usUninstall then begin
    if PathIsOurs(ExpandConstant('{app}'), PrevHadPathTask) then RemoveFromPath(ExpandConstant('{app}'));
    DropPathRecord;
    RemoveRunValueOf(ExpandConstant('{app}'));
    // The toolkit leaves this shared installer/zip ID in HKCU. Only the invoking user's
    // registration is removed, including when Setup installed for all users.
    if RegKeyExists(HKCU, 'Software\Classes\AppUserModelId\{#ToastId}') then
      if not RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\AppUserModelId\{#ToastId}') then
        Log('Could not delete the mdmix notification registration');
  end;
  if CurUninstallStep = usPostUninstall then begin
    // Settings, status cache and log. Kept unless the user says otherwise (silent uninstall keeps them).
    Data := ExpandConstant('{localappdata}\g6-gui');
    if DirExists(Data) and not UninstallSilent then
      if MsgBox('Also delete your mdmix settings and log? Saved profiles are kept.' #13#10 + Data,
        mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then begin
        DeleteMdmixData(Data);
        DeleteCliToggle;
      end;
  end;
end;
