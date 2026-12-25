; Inno Setup script for LumaDB. Built by scripts/package-windows.ps1, which passes
; /DVersion=<version> /DSource=<path to lumadb.exe> /DOutput=<dist dir>.
#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef NumericVersion
  #define NumericVersion "0.0.0"
#endif

[Setup]
AppId={{5F9831FB-E83F-43FF-8845-C1728C23589D}
AppName=LumaDB
AppVersion={#Version}
VersionInfoVersion={#NumericVersion}.0
AppPublisher=LumaDB
DefaultDirName={autopf}\LumaDB
DefaultGroupName=LumaDB
OutputDir={#Output}
OutputBaseFilename=LumaDB-{#Version}-windows-x86_64-setup
Compression=lzma2
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequiredOverridesAllowed=dialog
SetupIconFile=lumadb.ico
UninstallDisplayIcon={app}\lumadb.exe
WizardStyle=modern
CloseApplications=yes

[Files]
Source: "..\..\assets\THIRD-PARTY-NOTICES.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\LumaDB"; Filename: "{app}\lumadb.exe"
Name: "{autodesktop}\LumaDB"; Filename: "{app}\lumadb.exe"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Run]
Filename: "{app}\lumadb.exe"; Description: "Launch LumaDB"; Flags: nowait postinstall skipifsilent
