; Iris's installer (Inno Setup 6.7.4 or later; 6.6 brought dark mode).
;
;   iscc /DAppVersion=0.4.0 /DArch=x64 /DSourceExe=..\dist\iris-0.4.0.exe /O..\dist installer\arke.iss
;
; `cargo xtask build` runs this when Inno Setup is installed. It installs for the current user by
; default (%LOCALAPPDATA%\Programs\Iris, no administrator approval); the first dialog also offers
; "all users" (Program Files). Besides the files it only writes the uninstall entry Windows lists
; under Settings > Apps, and for all users Iris's COM class (see [Registry]).
;
; Iris's own updater runs a newer setup with /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
; /NOREDIRECTIONGUARD, and /LAUNCH to start Iris again when it is done (with /BACKGROUND: in the
; background, no window). Without /LAUNCH (Iris was quit) nothing starts; the next start is the new
; version.
;
; RedirectionGuard (#406): Inno Setup 6.7.0 and later turn on this Windows mitigation for Setup,
; and a process with it can't follow junctions a standard user made (Scoop's `current`: os error
; 448). 6.7.0 to 6.7.3 pass it on to the Iris started by [Run], and so does 6.7.4 when Setup didn't
; have to ask for elevation, as in a per-user install; Iris then starts itself again through the
; desktop shell (crates/app/src/platform/windows/redirection_guard.rs). An update is per-user and
; silent, so the updater turns the mitigation off for it (/NOREDIRECTIONGUARD); an install started
; by hand keeps it.
; Uninstalling runs `iris.exe --uninstall --quiet` first, which undoes what Iris changed itself
; (the search service, "Open folders in Iris", saved passwords, its data folders). Settings are
; kept or removed as asked; /KEEPSETTINGS or /REMOVESETTINGS answer for the in-app "Remove Iris".

; 6.7.0 to 6.7.3 pass RedirectionGuard on to the programs [Run] starts (see above).
#if Ver < EncodeVer(6,7,4)
  #error Inno Setup 6.7.4 or later is needed (6.7.0 to 6.7.3 pass RedirectionGuard on to Iris, #406)
#endif

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
; Previews only: /DWizardMode=light or dark; releases follow Windows (dynamic).
#ifndef WizardMode
  #define WizardMode "dynamic"
#endif
#ifndef SourceExe
  #error Pass /DSourceExe=<path to iris.exe>
#endif
#if Arch == "arm64"
  #define ArchSuffix "-arm64"
  #define ArchAllowed "arm64"
#else
  #define ArchSuffix ""
  #define ArchAllowed "x64compatible"
#endif

[Setup]
AppId={{6F95819B-AF2A-4EB9-BDAB-659372B310D4}
AppName=Iris
AppVersion={#AppVersion}
AppVerName=Iris {#AppVersion}
AppPublisher=Iris contributors
VersionInfoVersion={#Copy(AppVersion, 1, Pos("-", AppVersion + "-") - 1)}
VersionInfoProductName=Iris
VersionInfoDescription=Iris setup
DefaultDirName={autopf}\Iris
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed={#ArchAllowed}
ArchitecturesInstallIn64BitMode={#ArchAllowed}
MinVersion=10.0.17763
OutputBaseFilename=iris-{#AppVersion}{#ArchSuffix}-setup
SetupIconFile=..\crates\app\assets\brand\iris.ico
UninstallDisplayIcon={app}\iris.exe
UninstallDisplayName=Iris
WizardStyle=modern {#WizardMode}
WizardSizePercent=100
WizardImageFile=wizard-100.bmp,wizard-125.bmp,wizard-150.bmp,wizard-175.bmp,wizard-200.bmp
WizardSmallImageFile=wizard-small-100.bmp,wizard-small-125.bmp,wizard-small-150.bmp,wizard-small-175.bmp,wizard-small-200.bmp
; Dynamic mode takes separate images for dark; the transparent ones work on both backgrounds.
WizardImageFileDynamicDark=wizard-100.bmp,wizard-125.bmp,wizard-150.bmp,wizard-175.bmp,wizard-200.bmp
WizardSmallImageFileDynamicDark=wizard-small-100.bmp,wizard-small-125.bmp,wizard-small-150.bmp,wizard-small-175.bmp,wizard-small-200.bmp
WizardImageAlphaFormat=defined
WizardImageStretch=no
WizardImageBackColor=$fbfbfb
WizardImageBackColorDynamicDark=$272727
Compression=lzma2/max
SolidCompression=yes
; Iris is asked to quit first (PrepareToInstall); whatever is left is closed by Windows.
CloseApplications=force
CloseApplicationsFilter=iris.exe
RestartApplications=no

; Traditional and Simplified Chinese when this Inno Setup has them (they ship as unofficial
; translations in some versions).
#define ZhTw FileExists(CompilerPath + "Languages\ChineseTraditional.isl")
#define ZhCn FileExists(CompilerPath + "Languages\ChineseSimplified.isl")

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
#if ZhTw
Name: "zhtw"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
#endif
#if ZhCn
Name: "zhcn"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif

[Messages]
; The tasks page starts the install (no Ready page), and its button says so.
en.SelectTasksLabel2=Select the additional tasks you would like Setup to perform while installing [name], then click Install.

[CustomMessages]
en.CleanupFailed=Iris cleanup could not finish. The program has been kept so you can retry.
#if ZhTw
zhtw.CleanupFailed=Iris 未能完成清理，已保留程式，可重試
#endif
#if ZhCn
zhcn.CleanupFailed=Iris 未能完成清理，已保留程序，可重试
#endif
en.KeepSettings=Keep your Iris settings, pinned folders and workspaces for next time?
#if ZhTw
zhtw.KeepSettings=要保留 Iris 的設定、釘選的資料夾和工作區，下次安裝時繼續使用嗎？
#endif
#if ZhCn
zhcn.KeepSettings=要保留 Iris 的设置、固定的文件夹和工作区，下次安装时继续使用吗？
#endif

[Tasks]
; Shortcuts are made on a first install only (`Updating`, #1712): Setup would otherwise tick this
; again as the last install left it and bring back a shortcut the user deleted or moved.
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "iris.exe"; Flags: ignoreversion

[Icons]
; The installed copy's AppUserModelID (`crates/platform/src/windows/app_id.rs`): pinned from
; these, Iris shares the taskbar button of its windows (#589).
Name: "{autoprograms}\Iris"; Filename: "{app}\iris.exe"; AppUserModelID: "IrisExplorer.Iris"; Check: IsFirstInstall
Name: "{autodesktop}\Iris"; Filename: "{app}\iris.exe"; AppUserModelID: "IrisExplorer.Iris"; Tasks: desktopicon; Check: IsFirstInstall

[Registry]
; All users only (#451): "Open folders in Iris" points folders at Iris's COM class from HKCU, but a
; program running as administrator doesn't read per-user COM classes, so it got "Class not
; registered". The class in HKLM lets it reach Iris; RunAs "Interactive User" makes COM start
; iris.exe as the signed-in user, never as administrator. On its own (the setting off) nothing uses
; it. Uninstalling deletes both keys.
Root: HKLM; Subkey: "Software\Classes\CLSID\{{A86450A1-6770-479B-A6AF-6E7A3ECA9553}"; ValueType: string; ValueName: ""; ValueData: "Iris"; Flags: uninsdeletekey; Check: IsAdminInstallMode
Root: HKLM; Subkey: "Software\Classes\CLSID\{{A86450A1-6770-479B-A6AF-6E7A3ECA9553}"; ValueType: string; ValueName: "AppID"; ValueData: "{{A86450A1-6770-479B-A6AF-6E7A3ECA9553}"; Check: IsAdminInstallMode
Root: HKLM; Subkey: "Software\Classes\CLSID\{{A86450A1-6770-479B-A6AF-6E7A3ECA9553}\LocalServer32"; ValueType: string; ValueName: ""; ValueData: """{app}\iris.exe"""; Check: IsAdminInstallMode
Root: HKLM; Subkey: "Software\Classes\AppID\{{A86450A1-6770-479B-A6AF-6E7A3ECA9553}"; ValueType: string; ValueName: "RunAs"; ValueData: "Interactive User"; Flags: uninsdeletekey; Check: IsAdminInstallMode

[Run]
; Each Iris started here says so (`--from-setup`, and 0 in `--after-update 0`): it starts itself
; again through the desktop shell, or the programs it opens stay tied to Setup (#414).
Filename: "{app}\iris.exe"; Parameters: "--from-setup"; Description: "{cm:LaunchProgram,Iris}"; Flags: nowait postinstall skipifsilent runasoriginaluser
; After an update Iris reopens the tabs that were open (`--after-update`; 0: the old process is
; already gone, there is nothing to wait for).
Filename: "{app}\iris.exe"; Parameters: "--after-update 0"; Check: LaunchAfterUpdate; Flags: nowait runasoriginaluser
; Updated while Iris ran in the background with no window open: back in the background.
Filename: "{app}\iris.exe"; Parameters: "--from-setup --background"; Check: LaunchInBackground; Flags: nowait runasoriginaluser

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F95819B-AF2A-4EB9-BDAB-659372B310D4}_is1';
var
  KeepSettings: Boolean;
  { An Iris of this install mode is there already (set before anything is installed: Setup writes
    its own entry at the end). }
  Updating: Boolean;
{ For [Icons]: a Check names a function. }
function IsFirstInstall: Boolean;
begin
  Result := not Updating;
end;

{ An update has nothing to ask on the tasks page: its only task is a shortcut, and an update makes
  none. The page would offer the box ticked as the last install left it (#1712). }
function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = wpSelectTasks) and RegKeyExists(HKA, UninstallKey);
end;


function HasParam(Name: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), Name) = 0 then begin
      Result := True;
      Exit;
    end;
end;

{ Iris's updater passes /LAUNCH so the new version starts when the silent update is done. }
function LaunchAfterUpdate: Boolean;
begin
  Result := WizardSilent and HasParam('/LAUNCH') and not HasParam('/BACKGROUND');
end;

{ /LAUNCH /BACKGROUND: Iris ran in the background with no window, and goes back to that. }
function LaunchInBackground: Boolean;
begin
  Result := WizardSilent and HasParam('/LAUNCH') and HasParam('/BACKGROUND');
end;

{ Without the Ready page, the page before it starts the install: say so on its button. }
procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpSelectTasks then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
end;

{ Ask a running Iris to quit before its exe is replaced. Nothing happens when none is running. }
{ Deletes `Key`\command when it starts this program file, and the keys above it once they are
  empty (an empty one hides Windows' own), up to but not including `Top`. }
function HandBack(Key, Top: String): Boolean;
var
  Command, Exe, Delegate: String;
begin
  Result := False;
  Exe := ExpandConstant('{app}\iris.exe');
  if not RegQueryStringValue(HKCU, Key + '\command', '', Command) then
    Exit;
  if (CompareText(Command, '"' + Exe + '" "%1"') <> 0) and
     (CompareText(Command, '"' + Exe + '" --new-window "%1"') <> 0) and
     (CompareText(Command, '"' + Exe + '" --home') <> 0) then
    Exit;
  if RegQueryStringValue(HKCU, Key + '\command', 'DelegateExecute', Delegate) then
  begin
    if (Delegate <> '') and (CompareText(Delegate, '{A86450A1-6770-479B-A6AF-6E7A3ECA9553}') <> 0) then
      Exit;
    RegDeleteValue(HKCU, Key + '\command', 'DelegateExecute');
  end;
  Result := RegDeleteValue(HKCU, Key + '\command', '');
  RegDeleteKeyIfEmpty(HKCU, Key + '\command');
  while (CompareText(Key, Top) <> 0) and RegDeleteKeyIfEmpty(HKCU, Key) do
    Key := ExtractFileDir(Key);
  Log('Handed back to File Explorer: ' + Key);
end;

{ Removes the copy of Windows' "Open in new window" that Iris gives a place Win+E opens
  (home_specs in crates/core/src/folder_handler.rs), when it is still exactly that. Anything else
  in the key leaves all of it: it runs File Explorer as it is, and a key with no command would not
  (#2539). }
procedure HandBackHome(Clsid: String);
var
  Key, Text: String;
  Flags: Cardinal;
  Values, Keys: TArrayOfString;
begin
  Key := 'Software\Classes\CLSID\' + Clsid + '\shell\opennewwindow';
  if not RegGetValueNames(HKCU, Key, Values) or (GetArrayLength(Values) <> 3) then
    Exit;
  if not RegGetSubkeyNames(HKCU, Key, Keys) or (GetArrayLength(Keys) <> 1) then
    Exit;
  if not RegQueryDWordValue(HKCU, Key, 'LaunchExplorerFlags', Flags) or (Flags <> 1) then
    Exit;
  if not RegQueryStringValue(HKCU, Key, 'OnlyInBrowserWindow', Text) or (Text <> '') then
    Exit;
  if not RegQueryStringValue(HKCU, Key, 'MultiSelectModel', Text) or (Text <> 'Document') then
    Exit;
  if not RegGetValueNames(HKCU, Key + '\command', Values) or (GetArrayLength(Values) <> 1) then
    Exit;
  if not RegGetSubkeyNames(HKCU, Key + '\command', Keys) or (GetArrayLength(Keys) <> 0) then
    Exit;
  if not RegQueryStringValue(HKCU, Key + '\command', 'DelegateExecute', Text)
    or (CompareText(Text, '{11dbb47c-a525-400b-9e80-a54615a090c0}') <> 0) then
    Exit;
  RegDeleteKeyIncludingSubkeys(HKCU, Key);
  repeat
    Key := ExtractFileDir(Key);
  until (CompareText(Key, 'Software\Classes\CLSID') = 0) or not RegDeleteKeyIfEmpty(HKCU, Key);
end;

{ No Iris is left to open folders with: File Explorer opens them again, and Win+E. What
  `arke --restore-explorer` does, for when there is no program to run
  (crates/core/src/folder_handler.rs). The setting and Iris's own record of what was there before
  stay, so an Iris installed later takes folders over again. }
procedure HandFoldersBack;
var
  Opened, NewWindow: Boolean;
  ServerKey, ServerPath: String;
begin
  ServerKey := 'Software\Classes\CLSID\{A86450A1-6770-479B-A6AF-6E7A3ECA9553}\LocalServer32';
  if RegQueryStringValue(HKCU, ServerKey, '', ServerPath) and
     (CompareText(ServerPath, '"' + ExpandConstant('{app}\iris.exe') + '"') = 0) then
  begin
    RegDeleteValue(HKCU, ServerKey, '');
    RegDeleteKeyIfEmpty(HKCU, ServerKey);
    RegDeleteKeyIfEmpty(HKCU, ExtractFileDir(ServerKey));
  end;
  Opened := HandBack('Software\Classes\Folder\shell\open', 'Software\Classes\Folder');
  HandBack('Software\Classes\Folder\shell\explore', 'Software\Classes\Folder');
  NewWindow := HandBack('Software\Classes\Folder\shell\opennewwindow', 'Software\Classes\Folder');
  HandBack('Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow',
    'Software\Classes\CLSID');
  { These name no program: only beside verbs that were this install's, as another install may
    still want them. }
  if not (Opened or NewWindow) then
    Exit;
  HandBackHome('{679f85cb-0220-4080-b29b-5540cc05aab6}');
  HandBackHome('{f874310e-b6b7-47dc-bc84-b9e6b38f5903}');
  HandBackHome('{20D04FE0-3AEA-1069-A2D8-08002B30309D}');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Updating := RegKeyExists(HKA, UninstallKey);
  Result := '';
  if FileExists(ExpandConstant('{app}\iris.exe')) then
  begin
    { Returns once Iris is gone (up to 10 s); whatever is left is closed by Windows. }
    { Release only the original user's overrides for this exact installation.
      Keep the saved preference. If Setup fails, Explorer remains available. }
    if ExecAsOriginalUser(ExpandConstant('{app}\iris.exe'), '--quit --prepare-update', '',
      SW_HIDE, ewWaitUntilTerminated, Code) then
    begin
      if Code <> 0 then Result := CustomMessage('CleanupFailed');
    end
    else
      Log('Could not start the existing Iris. Continuing repair installation.');
  end
  else if Updating then
    HandFoldersBack;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Params: String;
  Code: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    if not FileExists(ExpandConstant('{app}\iris.exe')) then
    begin
      HandFoldersBack;
      Exit;
    end;
    if HasParam('/KEEPSETTINGS') then
      KeepSettings := True
    else if HasParam('/REMOVESETTINGS') then
      KeepSettings := False
    else if UninstallSilent then
      KeepSettings := False
    else
      KeepSettings := MsgBox(CustomMessage('KeepSettings'), mbConfirmation, MB_YESNO) = IDYES;
    Params := '--uninstall --quiet';
    if (not UninstallSilent) or HasParam('/FROMIRIS') then Params := Params + ' --report-failure';
    if HasParam('/KEEPOPENEDITS') then Params := Params + ' --keep-open-edits';
    if HasParam('/FORCEINUSE') then Params := Params + ' --force-in-use';
    if HasParam('/DISCARDEDITS') then Params := Params + ' --discard-edits';
    if KeepSettings then
      Params := Params + ' --keep-settings';
    repeat
      if Exec(ExpandConstant('{app}\iris.exe'), Params, '', SW_HIDE, ewWaitUntilTerminated, Code) then
        if Code = 0 then Break;
      Log(Format('Iris cleanup failed (%d)', [Code]));
      if UninstallSilent and not HasParam('/FROMIRIS') then Abort;
      if MsgBox(CustomMessage('CleanupFailed'), mbError, MB_RETRYCANCEL) <> IDRETRY then Abort;
    until False;
  end;
end;
