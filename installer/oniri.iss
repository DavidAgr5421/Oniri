; Instalador de Oniri para Windows (Inno Setup 6).
; Compilar desde la raíz del repo, tras `cargo build --release -p oniri-desktop`:
;   ISCC.exe /DAppVersion=0.1.0 installer\oniri.iss
; Resultado: installer\Output\Oniri-Setup-<versión>.exe

#define AppName "Oniri"
#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#define AppExe "oniri-desktop.exe"

[Setup]
AppId={{6E2B4F1A-3C7D-4E8B-9A10-0B1C2D3E4F50}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Oniri Team
AppPublisherURL=https://github.com/DavidAgr5421/Oniri
AppUpdatesURL=https://github.com/DavidAgr5421/Oniri/releases
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ChangesAssociations=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=Output
OutputBaseFilename=Oniri-Setup-{#AppVersion}
SetupIconFile=..\crates\oniri-desktop\assets\oniri.ico
UninstallDisplayIcon={app}\Oniri.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "associate_oniri"; Description: "Asociar archivos de proyecto .oniri con Oniri"; GroupDescription: "Asociaciones:"

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; DestName: "Oniri.exe"; Flags: ignoreversion
Source: "..\README_MCP.md"; DestDir: "{app}"; Flags: ignoreversion

[Registry]
Root: HKA; Subkey: "Software\Classes\.oniri"; ValueType: string; ValueName: ""; ValueData: "Oniri.Project"; Flags: uninsdeletevalue; Tasks: associate_oniri
Root: HKA; Subkey: "Software\Classes\Oniri.Project"; ValueType: string; ValueName: ""; ValueData: "Proyecto de Oniri"; Flags: uninsdeletekey; Tasks: associate_oniri
Root: HKA; Subkey: "Software\Classes\Oniri.Project\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\Oniri.exe,0"; Tasks: associate_oniri
Root: HKA; Subkey: "Software\Classes\Oniri.Project\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\Oniri.exe"" ""%1"""; Tasks: associate_oniri

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\Oniri.exe"
Name: "{group}\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\Oniri.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\Oniri.exe"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
