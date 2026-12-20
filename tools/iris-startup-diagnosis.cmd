@echo off
setlocal
title Iris - Startup diagnostics
echo Read-only check. Run before starting Iris manually.
powershell.exe -NoLogo -NoProfile -NonInteractive -Command ^
 "$ErrorActionPreference='Stop';" ^
 "function Report-Target($label,$path){if(!$path){Write-Output ($label+' missing');return}; $local=[Environment]::ExpandEnvironmentVariables($path); $exists=if($local -match '^[A-Za-z]:\\'){Test-Path -LiteralPath $local -PathType Leaf}else{'unknown'}; Write-Output ($label+' file='+[IO.Path]::GetFileName($local)+' exists='+$exists+' sameAsStartup='+($local -eq $script:startupExe))};" ^
 "'Time: '+(Get-Date -Format s); 'Session shell started: '+((Get-Process explorer -ErrorAction SilentlyContinue | Where-Object SessionId -eq (Get-Process -Id $PID).SessionId | Sort-Object StartTime | Select-Object -First 1).StartTime);" ^
 "$procs=@(Get-Process iris -ErrorAction SilentlyContinue); 'Iris process count: '+$procs.Count; foreach($proc in $procs){'Iris '+$proc.FileVersion+' started '+$proc.StartTime};" ^
 "try{$prefs=Get-Content -LiteralPath (Join-Path $env:APPDATA 'Iris\settings.json') -Raw -Encoding UTF8 | ConvertFrom-Json; 'Settings: autostart='+$prefs.autostart+' folders='+$prefs.open_folders_in_iris+' WinE='+$prefs.win_e_opens_iris}catch{'Settings unavailable'};" ^
 "$startup=[Environment]::GetFolderPath('Startup'); $default=Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Startup'; 'Standard startup folder: '+($startup -eq $default); $script:startupExe=$null;" ^
 "if($startup){$link=Join-Path $startup 'Iris.lnk';if(Test-Path -LiteralPath $link){try{$sc=(New-Object -ComObject WScript.Shell).CreateShortcut($link);$script:startupExe=$sc.TargetPath;Report-Target 'Startup' $script:startupExe;'Background argument: '+($sc.Arguments.Trim() -eq '--background');'Link updated: '+(Get-Item -LiteralPath $link).LastWriteTime}catch{'Startup link unreadable'}}else{'Startup link missing'}}else{'Startup folder unavailable'};" ^
 "foreach($h in 'HKCU','HKLM'){$k=Get-Item -LiteralPath ($h+':\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder') -ErrorAction SilentlyContinue;if($k){$v=$k.GetValue('Iris.lnk');if($v){$h+' StartupApproved first byte: '+$v[0]}}};" ^
 "$keys=[ordered]@{StartExplorer='CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command';FolderOpen='Folder\shell\open\command';NewWindow='Folder\shell\opennewwindow\command';COM='CLSID\{A86450A1-6770-479B-A6AF-6E7A3ECA9553}\LocalServer32'};" ^
 "foreach($name in $keys.Keys){$k=Get-Item -LiteralPath ('HKCU:\Software\Classes\'+$keys[$name]) -ErrorAction SilentlyContinue;if(!$k){$name+' no user override';continue};$cmd=[string]$k.GetValue('');if($cmd -match '^\x22([^\x22]+)\x22'){Report-Target $name $Matches[1]}else{$name+' no quoted executable'};if($name -ne 'COM'){$delegate=$k.GetValue('DelegateExecute');$kind=if($null -eq $delegate){'unset'}elseif(!$delegate){'empty'}elseif($delegate -eq '{A86450A1-6770-479B-A6AF-6E7A3ECA9553}'){'Iris'}else{'other'};$name+' delegate: '+$kind}};" ^
 "$log=Join-Path $env:LOCALAPPDATA 'Iris\iris.log';if(Test-Path -LiteralPath $log){'Recent startup events:';Get-Content -LiteralPath $log -Encoding UTF8 -Tail 5000 | ForEach-Object {if($_ -match '^\[([0-9T:.-]+) [^\]]*\] (main started|resident mode|launch: (?:--background|folder COM activation)|autostart shortcut (?:not updated|updated: enabled=\w+)|folder COM: (?:check passed|check failed|class registered)|folder handler: (?:cannot register|COM class written anew|already registered|wrote \d+ values)|portable: no startup shortcut|resident pipe:|--quit:|no resident Iris running)'){$Matches[1]+' '+$Matches[2]}} | Select-Object -Last 24}else{'No local Iris log'}"
echo.
if /i not "%~1"=="--no-pause" pause
endlocal
