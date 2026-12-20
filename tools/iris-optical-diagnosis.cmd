@echo off
setlocal
title Iris - Optical drive diagnostics
echo Read-only snapshot. No media or drive mappings will be changed.
echo.
powershell.exe -NoLogo -NoProfile -NonInteractive -Command ^
 "$ErrorActionPreference='Continue';" ^
 "'Time: '+(Get-Date -Format s);" ^
 "'Running Iris versions: '+((Get-Process iris -ErrorAction SilentlyContinue | ForEach-Object {$_.FileVersion} | Sort-Object -Unique) -join ', ');" ^
 "'Logical drives: '+([Environment]::GetLogicalDrives() -join ' ');" ^
 "try { $pc=(New-Object -ComObject Shell.Application).Namespace(17); 'This PC: '+(($pc.Items() | Where-Object {$_.Path -match '^[A-Za-z]:\\?$'} | ForEach-Object {$_.Path}) -join ' ') } catch { 'This PC: unavailable' };" ^
 "$cd=@(Get-CimInstance Win32_CDROMDrive); 'Optical devices: '+$cd.Count;" ^
 "foreach ($d in $cd) { $parent=(Get-PnpDeviceProperty -InstanceId $d.PNPDeviceID -KeyName 'DEVPKEY_Device_Parent' -ErrorAction SilentlyContinue).Data; $parent=($parent -split '\\' | Select-Object -First 2) -join '\';" ^
 "[pscustomobject]@{Drive=$d.Drive;Model=$d.Name;MediaLoaded=$d.MediaLoaded;Status=$d.Status;DeviceError=$d.ConfigManagerErrorCode;ParentType=$parent} | Format-List };" ^
 "'Windows optical volumes:'; Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=5' | Format-Table DeviceID,FileSystem,Size -AutoSize;" ^
 "$log=Join-Path $env:LOCALAPPDATA 'Iris\iris.log'; if(Test-Path -LiteralPath $log){ 'Recent drive events:'; Get-Content -LiteralPath $log -Tail 2500 | Where-Object {$_ -match 'iris_platform::windows::(optical|devnotify|eject)\] ([A-Z]:|shell drive notice|watching )|iris_app::drive_check\] the drives changed'} | Select-Object -Last 16 }"
echo.
if /i not "%~1"=="--no-pause" pause
endlocal
