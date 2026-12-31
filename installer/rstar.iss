; AppVersion 由 CI 通过 /DAppVersion 传入（取自 Cargo.toml），本地编译时默认如下
#ifndef AppVersion
  #define AppVersion "0.1.4"
#endif
#ifndef RstarDir
  #define RstarDir "..\target\release"
#endif
#ifndef ConcordDir
  #define ConcordDir "..\bin"
#endif
#ifndef SetupOutputDir
  #define SetupOutputDir "..\dist"
#endif

[Setup]
AppId={{e78b54a7-91f6-459b-847f-b3c64f73998b}}
AppName=Rstar
AppVersion={#AppVersion}
AppVerName=Rstar {#AppVersion}
AppPublisher=rzh0504
AppPublisherURL=https://github.com/rzh0504/Rstar
AppSupportURL=https://github.com/rzh0504/Rstar
DefaultDirName={localappdata}\Programs\Rstar
DefaultGroupName=Rstar
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir={#SetupOutputDir}
OutputBaseFilename=rstar-setup-{#AppVersion}
SetupIconFile=..\assets\rstar.ico
UninstallDisplayIcon={app}\rstar.exe
WizardStyle=modern dynamic
Compression=lzma2/ultra64
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
ChangesAssociations=no
VersionInfoVersion={#AppVersion}
VersionInfoDescription=Rstar 安装程序
VersionInfoProductName=Rstar

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加任务："

[Files]
Source: "{#RstarDir}\rstar.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#ConcordDir}\concord.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#ConcordDir}\concord_tsnet.dll"; DestDir: "{app}"; Flags: ignoreversion
#if FileExists(ConcordDir + "\LICENSE")
Source: "{#ConcordDir}\LICENSE"; DestDir: "{app}"; DestName: "LICENSE-concord.txt"; Flags: ignoreversion
#endif
#if FileExists(ConcordDir + "\THIRD_PARTY_NOTICES.md")
Source: "{#ConcordDir}\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; DestName: "THIRD_PARTY_NOTICES-concord.md"; Flags: ignoreversion
#endif

[Icons]
Name: "{group}\Rstar"; Filename: "{app}\rstar.exe"
Name: "{autodesktop}\Rstar"; Filename: "{app}\rstar.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\rstar.exe"; Description: "启动 Rstar"; Flags: nowait postinstall skipifsilent
