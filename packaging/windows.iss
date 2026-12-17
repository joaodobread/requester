; Instalador do Windows, para o usuário atual e sem pedir administrador.
; iscc /DVersion=0.1.0 packaging\windows.iss
#ifndef Version
  #error Informe a versao com /DVersion=
#endif

[Setup]
; Não mudar: é por este código que uma versão nova substitui a antiga.
AppId={{9B0C5F0E-5B3B-4B5F-9C0E-6E1B7D0E52A7}
AppName=Requester
AppVersion={#Version}
AppPublisher=joaodobread
AppPublisherURL=https://github.com/joaodobread/requester
DefaultDirName={autopf}\Requester
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\LICENSE
SetupIconFile=..\assets\requester.ico
UninstallDisplayIcon={app}\requester.exe
OutputDir=..\dist
OutputBaseFilename=Requester-{#Version}-windows-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "pt"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "..\target\release\requester.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"

[Icons]
Name: "{autoprograms}\Requester"; Filename: "{app}\requester.exe"
Name: "{autodesktop}\Requester"; Filename: "{app}\requester.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\requester.exe"; Description: "{cm:LaunchProgram,Requester}"; Flags: nowait postinstall skipifsilent
