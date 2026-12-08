; Build with scripts/package-windows.ps1 after building both release executables.
; StageDir contains only the audited payload assembled by that script.
#ifndef AppVersion
  #define AppVersion "0.1.0-alpha.2"
#endif
#ifndef FileVersion
  #define FileVersion "0.1.0.0"
#endif
#ifndef BuildId
  #error BuildId is required; use scripts/package-windows.ps1.
#endif
#ifndef StageDir
  #error StageDir is required; use scripts/package-windows.ps1.
#endif
#ifndef PackageOutputDir
  #error PackageOutputDir is required; use scripts/package-windows.ps1.
#endif
#if !FileExists(StageDir + "\assets\icons\s33d-seed.ico")
  #error The final seed installer icon is required.
#endif
#if !FileExists(StageDir + "\assets\icons\s33d-sprouted.ico")
  #error The final sprouted application icon is required.
#endif
#if !FileExists(StageDir + "\source\S33D-" + AppVersion + "-source.zip")
  #error The corresponding source archive is required.
#endif

#ifndef InstallLanguage
  #define InstallLanguage "en"
#endif
#if (InstallLanguage != "en") && (InstallLanguage != "zh-CN")
  #error InstallLanguage must be en or zh-CN.
#endif

[Setup]
AppId={{C9E61EA5-2E48-451C-A949-AF22067508AB}
AppName=S33D Alpha Preview
AppVersion={#AppVersion}
AppVerName=S33D Alpha Preview {#AppVersion}
AppPublisher=YDZM
VersionInfoVersion={#FileVersion}
VersionInfoProductVersion={#FileVersion}
VersionInfoProductTextVersion={#AppVersion}
VersionInfoTextVersion={#AppVersion}
VersionInfoDescription=S33D Alpha Preview Setup
VersionInfoCompany=YDZM
DefaultDirName={localappdata}\Programs\S33D Alpha Preview
DefaultGroupName=S33D Alpha Preview
DisableProgramGroupPage=yes
ShowLanguageDialog=no
UsePreviousLanguage=no
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.17763
WizardStyle=modern
SetupIconFile={#StageDir}\assets\icons\s33d-seed.ico
UninstallDisplayIcon={app}\assets\icons\s33d-sprouted.ico
UninstallDisplayName=S33D Alpha Preview {#AppVersion}
InfoBeforeFile={#StageDir}\INSTALL-README.txt
OutputDir={#PackageOutputDir}
OutputBaseFilename=S33D-{#AppVersion}-build-{#BuildId}-windows-x64-{#InstallLanguage}-setup
Compression=lzma2
SolidCompression=yes
CloseApplications=no
RestartApplications=no
Uninstallable=yes
SetupLogging=yes

[Languages]
#if InstallLanguage == "zh-CN"
Name: "chinesesimplified"; MessagesFile: "languages\ChineseSimplified.isl"
#else
Name: "english"; MessagesFile: "compiler:Default.isl"
#endif

[CustomMessages]
#if InstallLanguage == "zh-CN"
S33DDesktop=创建桌面快捷方式
S33DShortcuts=快捷方式：
S33DUninstall=卸载 S33D Alpha Preview
S33DUpdateBlocked=程序或 Agent 文件正在使用中，或安装目录不可写，无法更新 S33D。请关闭 S33D 及其 Agent 连接，检查安装目录权限后重试。尚未替换任何程序文件。
S33DInstallIdError=无法写入本次安装标识。请检查安装目录的写入权限，然后重新运行安装程序。
#else
S33DDesktop=Create a desktop shortcut
S33DShortcuts=Shortcuts:
S33DUninstall=Uninstall S33D Alpha Preview
S33DUpdateBlocked=S33D cannot be updated while its program or Agent files are in use or not writable. Close S33D and its Agent connections, check access to the installation folder, then retry. No application files have been replaced.
S33DInstallIdError=Setup could not save the installation ID. Check write access to the installation directory and run Setup again.
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:S33DDesktop}"; GroupDescription: "{cm:S33DShortcuts}"; Flags: unchecked

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\S33D Alpha Preview"; Filename: "{app}\s33d-app.exe"; WorkingDir: "{app}"; IconFilename: "{app}\assets\icons\s33d-sprouted.ico"
Name: "{autodesktop}\S33D Alpha Preview"; Filename: "{app}\s33d-app.exe"; WorkingDir: "{app}"; IconFilename: "{app}\assets\icons\s33d-sprouted.ico"; Tasks: desktopicon
Name: "{group}\{cm:S33DUninstall}"; Filename: "{uninstallexe}"

[UninstallDelete]
Type: files; Name: "{app}\install-instance-id.txt"

; User projects, %LOCALAPPDATA%\S33D, and external Agent registration survive.

[Code]
var
  InstallId: String;
  InstallIdWritten: Boolean;

function CoCreateGuid(var Guid: TGUID): HResult;
  external 'CoCreateGuid@ole32.dll stdcall';
function StringFromGUID2(var Guid: TGUID; Buffer: String; Size: Integer): Integer;
  external 'StringFromGUID2@ole32.dll stdcall';
function MoveFileEx(OldName, NewName: String; Flags: LongWord): Boolean;
  external 'MoveFileExW@kernel32.dll stdcall';

function OpenUpdateTarget(FileName: String; DesiredAccess, ShareMode: LongWord;
  SecurityAttributes: THandle; CreationDisposition, FlagsAndAttributes: LongWord;
  TemplateFile: THandle): THandle;
  external 'CreateFileW@kernel32.dll stdcall';

function CloseUpdateTarget(Handle: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';

function CanUpdateExecutable(const FileName: String): Boolean;
var
  Handle: THandle;
begin
  Result := True;
  if not FileExists(FileName) then
    Exit;
  { Check write access without changing bytes. Sharing zero also detects a
    running executable or another process holding the file open. }
  Handle := OpenUpdateTarget(FileName, $C0000000, 0, 0, 3, $80, 0);
  if Handle = THandle(-1) then
    Result := False
  else
    CloseUpdateTarget(Handle);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Guid: TGUID;
  Buffer, Marker: String;
begin
  Result := '';
  if not CanUpdateExecutable(ExpandConstant('{app}\s33d-app.exe')) or
     not CanUpdateExecutable(ExpandConstant('{app}\s33d-agent.exe')) then begin
    Log('S33D upgrade preflight blocked before file copy.');
    Result := ExpandConstant('{cm:S33DUpdateBlocked}');
    Exit;
  end;

  Marker := ExpandConstant('{app}\install-instance-id.txt');
  SetLength(Buffer, 39);
  if DirExists(Marker) or not CanUpdateExecutable(Marker) or
     (CoCreateGuid(Guid) <> 0) or (StringFromGUID2(Guid, Buffer, 39) <> 39) then begin
    Result := ExpandConstant('{cm:S33DInstallIdError}');
    Exit;
  end;
  InstallId := Lowercase(Copy(Buffer, 2, 36));
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Marker, Temp: String;
begin
  if CurStep = ssPostInstall then begin
    { PerformInstall has succeeded, including uninstall registration. A failed
      or cancelled upgrade leaves the previous installation ID intact. }
    Marker := ExpandConstant('{app}\install-instance-id.txt');
    Temp := Marker + '.' + InstallId + '.tmp';
    try
      if SaveStringToFile(Temp, Utf8Encode(InstallId), False) then
        InstallIdWritten := MoveFileEx(Temp, Marker, $1 or $8);
    finally
      if not InstallIdWritten then DeleteFile(Temp);
    end;
    if not InstallIdWritten then
      RaiseException(ExpandConstant('{cm:S33DInstallIdError}'));
  end;
end;

function GetCustomSetupExitCode: Integer;
begin
  Result := 0;
  if not InstallIdWritten then Result := 10;
end;
