[Setup]
AppId=com.auraterm.native.preview
AppName=AuraTerm Native Preview
AppPublisher=Aura X Labs
AppVersion={#Version}
VersionInfoVersion={#Version}.0
DefaultDirName={localappdata}\Programs\AuraTerm Native Preview
UsePreviousAppDir=no
UsePreviousTasks=no
UsePreviousGroup=no
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
OutputDir={#Output}
OutputBaseFilename={#Base}
SetupIconFile={#Icon}
Compression=lzma2/fast
SolidCompression=yes
CloseApplications=no
RestartApplications=no
UninstallDisplayIcon={app}\auraterm.exe
CreateUninstallRegKey=not Drill
ChangesAssociations=no
#ifdef SignRelease
SignTool=preview
SignedUninstaller=yes
#endif

[Files]
Source: "{#Binary}"; DestDir: "{app}"; DestName: "auraterm.exe"; Flags: ignoreversion
Source: "{#LicensePath}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Marker}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\AuraTerm Native Preview"; Filename: "{app}\auraterm.exe"; Check: not Drill

[Code]
function Drill: Boolean;
begin
  Result := ExpandConstant('{param:PREVIEWDRILL|0}') = '1';
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Current: AnsiString;
  Marker: String;
  Previous, Next: Int64;
begin
  Result := '';
  Marker := ExpandConstant('{app}\preview.version');
  if (FileExists(ExpandConstant('{app}\auraterm.exe')) or FileExists(ExpandConstant('{app}\auraterm-native.exe'))) and not FileExists(Marker) then
    Result := 'Choose an empty directory or an existing native preview.'
  else if FileExists(Marker) then begin
    if not LoadStringFromFile(Marker, Current) or
       not StrToVersion(Trim(String(Current)), Previous) or
       not StrToVersion('{#Version}', Next) then
      Result := 'Invalid preview version marker.'
    else if (ComparePackedVersion(Previous, Next) > 0) and
            (ExpandConstant('{param:PREVIEWROLLBACK|0}') <> '1') then
      Result := 'Downgrade blocked. Verify the older package and back up data before rollback.';
  end;
end;
