; Inno Setup script untuk McLight (install per-user, bisa auto-update).
; Build: ISCC.exe /DMyAppVersion=0.2.0 installer\mclight.iss

#ifndef MyAppVersion
#define MyAppVersion "0.2.0"
#endif

#define MyAppName "McLight"
#define MyAppPublisher "famgua-gif"
#define MyAppURL "https://github.com/famgua-gif/mclight"
#define MyAppExeName "mclight.exe"

[Setup]
; AppId tetap supaya update/install ulang menimpa instalasi yang sama.
AppId={{8E3B6C2A-7F4D-4B71-9A5E-2C1D0F6B7A91}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}/releases
DefaultDirName={localappdata}\Programs\McLight
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
; Per-user tanpa admin: folder exe harus bisa ditulis supaya auto-update bisa mengganti exe.
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=McLight-Setup-{#MyAppVersion}
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
DisableDirPage=auto
CloseApplications=yes
CloseApplicationsFilter={#MyAppExeName}
RestartApplications=no
SetupLogging=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\mclight.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\Uninstall {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent
