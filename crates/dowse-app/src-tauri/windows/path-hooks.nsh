; PATH 钩子（issue #13）：装完把安装目录写进用户 PATH，让 `dowse` 命令
; （sidecar 打进来的 CLI）开箱可用；卸载时对应移除。
;
; 注意事项（RED-APP-03）：
; 1. 绝不能用 `[Environment]::SetEnvironmentVariable(..., 'User')`：该方法会把
;    `HKCU\Environment\Path` 从 `REG_EXPAND_SZ` 永久降级为 `REG_SZ`，展开并破坏
;    `%USERPROFILE%` 等动态变量。这里统一走 `RegistryKey.GetValue(..., DoNotExpandEnvironmentNames)`
;    + `SetValue(..., RegistryValueKind::ExpandString)` 并通过 `SendMessageTimeout`
;    广播 `WM_SETTINGCHANGE`（`"Environment"`）。
; 2. 绝不将 `$INSTDIR` 直接拼入 PowerShell 代码字面量（防止 `O'Brien` 等含单引号路径
;    语法报错或注入），而是通过 `Kernel32::SetEnvironmentVariableW` 写入当前进程环境变量
;    `DOWSE_INSTDIR`，PowerShell 内从 `$env:DOWSE_INSTDIR` 安全读取。
; 3. `nsExec::ExecToLog` 会把退出码压入 NSIS 栈，每次调用后必须紧跟 `Pop $0` 清理栈。

!include "${__FILEDIR__}\legacy-install.nsh"

!macro NSIS_HOOK_PREINSTALL
  !insertmacro DOWSE_MIGRATE_LEGACY_INSTALL
!macroend

!macro NSIS_HOOK_POSTINSTALL
  DetailPrint "Adding $INSTDIR to user PATH"
  System::Call 'Kernel32::SetEnvironmentVariableW(w "DOWSE_INSTDIR", w "$INSTDIR")i.r0'
  StrCpy $1 "$$dir=$$env:DOWSE_INSTDIR;if(!$$dir){exit};$$d=$$dir.Trim().TrimEnd([char]92);if(!$$d){exit};$$key=[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment',$$true);if(!$$key){$$key=[Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')};$$p=[string]$$key.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames);"
  StrCpy $1 "$1 $$l=@($$p-split';'|?{$$_.Trim()});if(!($$l|?{$$_.Trim().TrimEnd([char]92)-ieq$$d})){$$newPath=($$l+$$d)-join';';$$key.SetValue('Path',$$newPath,[Microsoft.Win32.RegistryValueKind]::ExpandString);try{Add-Type -Namespace W -Name N -Member ('[DllImport({0}user32.dll{0},CharSet=CharSet.Unicode)]public static extern IntPtr SendMessageTimeout(IntPtr h,int m,IntPtr w,string l,int f,int t,out IntPtr r);'-f[char]34);$$r=[IntPtr]0;[void][W.N]::SendMessageTimeout([IntPtr]0xffff,26,[IntPtr]0,'Environment',2,5000,[ref]$$r)}catch{}};$$key.Close()"
  nsExec::ExecToLog 'powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "$1"'
  Pop $0
  System::Call 'Kernel32::SetEnvironmentVariableW(w "DOWSE_INSTDIR", p 0)i.r0'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DetailPrint "Removing $INSTDIR from user PATH"
  System::Call 'Kernel32::SetEnvironmentVariableW(w "DOWSE_INSTDIR", w "$INSTDIR")i.r0'
  StrCpy $1 "$$dir=$$env:DOWSE_INSTDIR;if(!$$dir){exit};$$d=$$dir.Trim().TrimEnd([char]92);if(!$$d){exit};$$key=[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment',$$true);if(!$$key){exit};$$p=$$key.GetValue('Path',$$null,[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames);"
  StrCpy $1 "$1 if($$null -ne $$p){$$l=@([string]$$p-split';'|?{$$_.Trim()});$$f=@($$l|?{$$_.Trim().TrimEnd([char]92)-ine$$d});if($$f.Count -lt $$l.Count){$$newPath=$$f-join';';$$key.SetValue('Path',$$newPath,[Microsoft.Win32.RegistryValueKind]::ExpandString);try{Add-Type -Namespace W -Name N -Member ('[DllImport({0}user32.dll{0},CharSet=CharSet.Unicode)]public static extern IntPtr SendMessageTimeout(IntPtr h,int m,IntPtr w,string l,int f,int t,out IntPtr r);'-f[char]34);$$r=[IntPtr]0;[void][W.N]::SendMessageTimeout([IntPtr]0xffff,26,[IntPtr]0,'Environment',2,5000,[ref]$$r)}catch{}}};$$key.Close()"
  nsExec::ExecToLog 'powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "$1"'
  Pop $0
  System::Call 'Kernel32::SetEnvironmentVariableW(w "DOWSE_INSTDIR", p 0)i.r0'
!macroend
