; Windows installer (Inno Setup 6). Built by the CI after the release build (the CI copies it to dist\MapScraper.exe): iscc /DAppVersion=X.Y.Z installer\MapScraper.iss
; Per-user install, no administrator rights: files in %LOCALAPPDATA%\Programs, keys in HKCU only.
; The settings (config.json) and the workshop cache are never touched by the uninstaller.
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6D3B7A52-4E0C-4B7B-9F1A-2C5E8B1D7A90}
AppName=MapScraper
AppVersion={#AppVersion}
AppPublisher=SpySpaille
AppPublisherURL=https://github.com/Augaton/mapscrapper
DefaultDirName={autopf}\MapScraper
DefaultGroupName=MapScraper
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
UninstallDisplayIcon={app}\MapScraper.exe
OutputDir=..\dist
OutputBaseFilename=MapScraper-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern dark
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked
Name: "contextmenu"; Description: "{cm:ContextMenu}"

[CustomMessages]
english.ContextMenu=Add "Extract with MapScraper" to the right-click menu of .vmf and .bsp files
french.ContextMenu=Ajouter « Extract with MapScraper » au menu clic droit des fichiers .vmf et .bsp

[Files]
Source: "..\dist\MapScraper.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\MapScraper"; Filename: "{app}\MapScraper.exe"; Parameters: "--gui"
Name: "{autodesktop}\MapScraper"; Filename: "{app}\MapScraper.exe"; Parameters: "--gui"; Tasks: desktopicon

[Run]
; The program writes its own Explorer keys (src/winshell.js), so the entry always matches its language and path.
Filename: "{app}\MapScraper.exe"; Parameters: "--install-context-menu"; Flags: runhidden; Tasks: contextmenu
Filename: "{app}\MapScraper.exe"; Parameters: "--gui"; Description: "{cm:LaunchProgram,MapScraper}"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\MapScraper.exe"; Parameters: "--uninstall-context-menu"; Flags: runhidden; RunOnceId: "ContextMenu"
