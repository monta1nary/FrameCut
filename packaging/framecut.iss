; FrameCut installer (Inno Setup 6.3+ or 7). Built by scripts\build-release.ps1,
; which passes the version and the folder with the files to ship:
;   ISCC /DAppVersion=0.4.3 /DAppNumericVersion=0.4.3 /DStageDir=<folder> /DOutputDir=<folder> packaging\framecut.iss
; Installs for the current user only, without administrator rights.

#ifndef AppVersion
  #error Pass the version: ISCC /DAppVersion=x.y.z
#endif
#ifndef AppNumericVersion
  #define AppNumericVersion AppVersion
#endif
#ifndef StageDir
  #error Pass the folder with the files to ship: ISCC /DStageDir=...
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif

[Setup]
; Never change AppId: an installation with another one is a different program
; to Windows, and updates would no longer replace it.
AppId={{1AF16FF1-0B4F-4DF1-9760-8EF1A3C6127A}
AppName=FrameCut
AppVersion={#AppVersion}
AppVerName=FrameCut {#AppVersion}
AppPublisher=FrameCut
VersionInfoVersion={#AppNumericVersion}
VersionInfoProductName=FrameCut
VersionInfoDescription=FrameCut Setup
UninstallDisplayName=FrameCut
UninstallDisplayIcon={app}\framecut.exe
; Current user only: {autopf} is %LOCALAPPDATA%\Programs.
PrivilegesRequired=lowest
DefaultDirName={autopf}\FrameCut
DisableDirPage=auto
DisableProgramGroupPage=yes
SetupArchitecture=x64
ArchitecturesAllowed=x64compatible
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename=FrameCut-{#AppVersion}-Setup
SetupIconFile=..\assets\icon2\framecut.ico
WizardSmallImageFile=..\assets\icon2\framecut-bw-dark.png
WizardStyle=modern
Compression=lzma2/ultra64
SolidCompression=yes
; Always ask: the language of Windows is preselected, but a Russian speaker
; on an English Windows can still pick Russian.
ShowLanguageDialog=yes
; A running FrameCut is closed before its files are replaced.
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ru"; MessagesFile: "compiler:Languages\Russian.isl"

[CustomMessages]
en.Integration=Explorer:
ru.Integration=Проводник:
en.ShellMenu=Add FrameCut to the context menu of video files (mp4, mkv, mov, webm, avi)
ru.ShellMenu=Добавить FrameCut в контекстное меню видеофайлов (mp4, mkv, mov, webm, avi)
en.ShellMenuFailed=FrameCut was installed, but its context menu items could not be added (code %1). They can be added later in the program's settings (⚙).
ru.ShellMenuFailed=FrameCut установлен, но пункты контекстного меню добавить не удалось (код %1). Их можно добавить позже в настройках программы (⚙).
en.DeleteSettings=Also delete FrameCut settings, cache and logs?%n%n%1%n%2%n%nIf they are kept, a later installation of FrameCut picks them up.
ru.DeleteSettings=Удалить также настройки, кэш и логи FrameCut?%n%n%1%n%2%n%nЕсли их оставить, следующая установка FrameCut их подхватит.
en.Comment=Quick video trimming
ru.Comment=Быстрая обрезка видео

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "shellmenu"; Description: "{cm:ShellMenu}"; GroupDescription: "{cm:Integration}"

[InstallDelete]
; Left by scripts\install.ps1, which installed into the same folder.
Type: files; Name: "{app}\uninstall.ps1"
; Licenses are shipped as a whole: nothing from an older version stays.
Type: filesandordirs; Name: "{app}\licenses"
; The desktop shortcut follows the checkbox on every installation.
Type: files; Name: "{autodesktop}\FrameCut.lnk"; Tasks: not desktopicon

[Files]
Source: "{#StageDir}\framecut.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\ffmpeg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\ffprobe.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\framecut.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\FrameCut"; Filename: "{app}\framecut.exe"; WorkingDir: "{app}"; Comment: "{cm:Comment}"
Name: "{autodesktop}\FrameCut"; Filename: "{app}\framecut.exe"; WorkingDir: "{app}"; Comment: "{cm:Comment}"; Tasks: desktopicon

[Run]
Filename: "{app}\framecut.exe"; Description: "{cm:LaunchProgram,FrameCut}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: dirifempty; Name: "{app}"

[Code]
const
  // The «Installed apps» entry of scripts\install.ps1 (its key kept the program's old name).
  ScriptUninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\QuickCut';

function RunFrameCut(const Params: String): Integer;
var
  Code: Integer;
begin
  if not FileExists(ExpandConstant('{app}\framecut.exe')) then
    Result := -1
  else if Exec(ExpandConstant('{app}\framecut.exe'), Params, '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Result := Code
  else
    Result := -1;
end;

// What an installation made by scripts\install.ps1, or by QuickCut, the
// program's old name, leaves behind: the program itself is replaced by this one.
procedure RemoveOlderInstallation;
var
  Name: String;
begin
  if RegQueryStringValue(HKCU, ScriptUninstallKey, 'DisplayName', Name) and
     ((Name = 'FrameCut') or (Name = 'QuickCut')) then
    RegDeleteKeyIncludingSubkeys(HKCU, ScriptUninstallKey);
  DeleteFile(ExpandConstant('{userprograms}\QuickCut.lnk'));
  DeleteFile(ExpandConstant('{userdesktop}\QuickCut.lnk'));
  if FileExists(ExpandConstant('{localappdata}\Programs\QuickCut\quickcut.exe')) then
    DelTree(ExpandConstant('{localappdata}\Programs\QuickCut'), True, True, True);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if CurStep <> ssPostInstall then
    exit;
  RemoveOlderInstallation;
  // The program writes and removes its menu items itself, so they are the same
  // as from its settings; both also remove the items of the old name.
  if WizardIsTaskSelected('shellmenu') then
  begin
    Code := RunFrameCut('--register-shell');
    if Code <> 0 then
      SuppressibleMsgBox(FmtMessage(CustomMessage('ShellMenuFailed'), [IntToStr(Code)]), mbError, MB_OK, IDOK);
  end
  else
    RunFrameCut('--unregister-shell');
  // Explorer caches icons: show the program's icon at once.
  Exec(ExpandConstant('{sys}\ie4uinit.exe'), '-show', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Settings, Cache: String;
begin
  if CurUninstallStep = usUninstall then
    // While the program is still there.
    RunFrameCut('--unregister-shell');
  if CurUninstallStep = usPostUninstall then
  begin
    Settings := ExpandConstant('{userappdata}\FrameCut');
    Cache := ExpandConstant('{localappdata}\FrameCut');
    // Kept by default, and always in a silent uninstall.
    if (DirExists(Settings) or DirExists(Cache)) and not UninstallSilent then
      // A yes/no question: the buttons are in the language of Windows, so the
      // text does not name them. "No" is the default.
      if MsgBox(FmtMessage(CustomMessage('DeleteSettings'), [Settings, Cache]),
                mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      begin
        DelTree(Settings, True, True, True);
        DelTree(Cache, True, True, True);
      end;
  end;
end;