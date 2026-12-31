; Bro Tools installer. packaging/windows/build.sh passes Version and Numeric.
[Setup]
; Windows recognizes later versions by this value. Never change it.
AppId={{44C9B6D2-912F-48BC-91BF-7B30FB6D1954}
AppName=Bro Tools
AppVersion={#Version}
AppPublisher=Bro Tools
AppPublisherURL=https://greghavens.github.io/brotools/
UninstallDisplayName=Bro Tools
UninstallDisplayIcon={app}\Bro Tools.exe
VersionInfoVersion={#Numeric}
; Installs for the current user, without administrator rights.
PrivilegesRequired=lowest
DefaultDirName={autopf}\Bro Tools
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
ChangesAssociations=yes
WizardStyle=modern
SetupIconFile=..\..\..\assets\brand\brotools.ico
SourceDir=..\..\target\dist\windows
OutputDir=..
OutputBaseFilename=Bro-Tools-{#Version}-Windows-Setup
#ifdef Sign
SignTool=sign
#endif

[Files]
Source: "Bro Tools.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "brotools.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "brotools-plugin-helper.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "License.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "Third-party licenses.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "Rust library licenses.html"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Bro Tools"; Filename: "{app}\Bro Tools.exe"

[Registry]
Root: HKA; Subkey: "Software\Classes\BroTools.Session"; ValueType: string; ValueData: "Bro Tools session"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\BroTools.Session\DefaultIcon"; ValueType: string; ValueData: "{app}\Bro Tools.exe,0"
Root: HKA; Subkey: "Software\Classes\BroTools.Session\shell\open\command"; ValueType: string; ValueData: """{app}\Bro Tools.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\.brotools"; Flags: uninsdeletekeyifempty
; Leave another program's claim alone. The uninstaller removes only its own, below.
Root: HKA; Subkey: "Software\Classes\.brotools"; ValueType: string; ValueData: "BroTools.Session"; Flags: createvalueifdoesntexist
Root: HKA; Subkey: "Software\Classes\.brotools\OpenWithProgids"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\.brotools\OpenWithProgids"; ValueType: string; ValueName: "BroTools.Session"; Flags: uninsdeletevalue
; Offer to open Pro Tools sessions, but leave the default program alone.
Root: HKA; Subkey: "Software\Classes\BroTools.ProToolsSession"; ValueType: string; ValueData: "Pro Tools session"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\BroTools.ProToolsSession\DefaultIcon"; ValueType: string; ValueData: "{app}\Bro Tools.exe,0"
Root: HKA; Subkey: "Software\Classes\BroTools.ProToolsSession\shell\open\command"; ValueType: string; ValueData: """{app}\Bro Tools.exe"" ""%1"""
Root: HKA; Subkey: "Software\Classes\.ptx"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\.ptx\OpenWithProgids"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\.ptx\OpenWithProgids"; ValueType: string; ValueName: "BroTools.ProToolsSession"; Flags: uninsdeletevalue

[Run]
Filename: "{app}\Bro Tools.exe"; Description: "Open Bro Tools"; Flags: nowait postinstall skipifsilent

[Code]
{ Windows cannot replace or remove a program while it runs. }
function Running: Boolean;
var
  Name: String;
begin
  Name := ExpandConstant('{app}\brotools.exe');
  Result := False;
  if FileExists(Name) then
    try
      TFileStream.Create(Name, fmOpenReadWrite or fmShareDenyNone).Free;
    except
      Result := True;
    end;
end;

function InitializeUninstall: Boolean;
begin
  Result := True;
  while Result and Running do
    Result := SuppressibleMsgBox('Bro Tools is open. Save your work and close it, then choose Retry.',
      mbError, MB_RETRYCANCEL, IDCANCEL) = IDRETRY;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Owner: String;
begin
  if (CurUninstallStep = usUninstall) and
     RegQueryStringValue(HKA, 'Software\Classes\.brotools', '', Owner) and (Owner = 'BroTools.Session') then
    RegDeleteValue(HKA, 'Software\Classes\.brotools', '');
end;
