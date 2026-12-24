# Temporary: a sound card and two controllers that are not there, and who sees them.
$ErrorActionPreference = 'Continue'
$jdk = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { $env:JAVA_HOME_21_arm64 } else { $env:JAVA_HOME_21_X64 }
$arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { '-arm64' } else { '' }
"jdk $jdk"; [Environment]::OSVersion.VersionString; (Get-ComputerInfo OsName, OsBuildNumber | Out-String).Trim()
$lib = 'C:\try\lib'
mkdir $lib, C:\try\own, C:\vigem | Out-Null
Copy-Item -Recurse $jdk C:\try\jdk
$java = 'C:\try\jdk\bin\java.exe'
foreach ($one in 'lwjgl', 'lwjgl-openal', 'lwjgl-glfw', 'lwjgl-sdl') {
  foreach ($kind in '', "-natives-windows$arch") {
    Invoke-WebRequest "https://repo1.maven.org/maven2/org/lwjgl/$one/3.4.3/$one-3.4.3$kind.jar" -OutFile "$lib\$one$kind.jar"
  }
}
& C:\try\jdk\bin\javac.exe -cp "$lib\*" -d $lib ..\.github\try\Try.java
$cp = "$lib;" + ((Get-ChildItem $lib -Filter *.jar).FullName -join ';')
Copy-Item (Get-ChildItem target\debug -Recurse -Filter voice_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName C:\try\voice_try.exe
$exe = 'C:\try\voice_try.exe'
icacls C:\try /grant "${env:USERNAME}:(OI)(CI)F" /T /Q | Out-Null
function Try-It($how, $caps, $what) {
  "---- $how caps $caps"
  & $exe $how $caps $java $lib C:\try\own '-cp' $cp Try @what 2>&1 | ForEach-Object { "$_" } | Select-String -NotMatch 'mixer|Sharing is only|^\s+at '
}
# The same by somebody with no rights over this computer.
function Try-Plain($how, $what) {
  "---- $how, no administrator"
  Remove-Item C:\try\plain.txt -ErrorAction SilentlyContinue
  Set-Content C:\try\plain.cmd "@echo off`r`nwhoami /groups | findstr /c:`"Mandatory Label`" /c:`"BUILTIN\Administrators`" > C:\try\plain.txt`r`n$exe $how - $java $lib C:\try\plainown -cp $cp Try $($what -join ' ') >> C:\try\plain.txt 2>&1`r`necho done >> C:\try\plain.txt"
  runas /trustlevel:0x20000 "cmd.exe /c C:\try\plain.cmd" | Out-Null
  for ($i = 0; $i -lt 90 -and -not (Select-String -Quiet '^done' C:\try\plain.txt -ErrorAction SilentlyContinue); $i++) { Start-Sleep 1 }
  Get-Content C:\try\plain.txt | Select-String -NotMatch 'mixer|Sharing is only|^\s+at '
}

# The controllers.
gh release download v1.22.0 --repo nefarius/ViGEmBus --pattern ViGEmBus_1.22.0_x64_x86_arm64.exe --dir C:\vigem
if ((Get-FileHash C:\vigem\ViGEmBus_1.22.0_x64_x86_arm64.exe).Hash -ne '89220A7865076B342892F98865F3499FB7C4CFD673159E89D352C360FD014C6A') { throw 'not that driver' }
$p = Start-Process C:\vigem\ViGEmBus_1.22.0_x64_x86_arm64.exe -ArgumentList '/exenoui /qn /norestart' -PassThru -Wait
"driver: $($p.ExitCode)"
Get-ChildItem C:\Windows\INF\xusb*, C:\Windows\System32\DriverStore\FileRepository\xusb*, C:\Windows\System32\DriverStore\FileRepository\xinput* -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FullName
Invoke-WebRequest https://api.nuget.org/v3-flatcontainer/nefarius.vigem.client/1.21.256/nefarius.vigem.client.1.21.256.nupkg -OutFile C:\vigem\client.zip
if ((Get-FileHash C:\vigem\client.zip).Hash -ne 'FF460031B33E0882CD1166FE2D072D0FE97578480C61ED85DCCFA6C930FDB55E') { throw 'not that client' }
Expand-Archive C:\vigem\client.zip C:\vigem\client
$pads = Start-Process pwsh -ArgumentList '-File', "$PSScriptRoot\pads.ps1" -PassThru -NoNewWindow -RedirectStandardOutput C:\vigem\pads.txt -RedirectStandardError C:\vigem\pads.err
Start-Sleep 40
Get-Content C:\vigem\pads.txt, C:\vigem\pads.err
Get-PnpDevice -PresentOnly | Where-Object { $_.FriendlyName -match 'ViGEm|Xbox|Wireless|game|HID|Virtual' -or $_.InstanceId -match 'VID_045E|VID_054C' -or $_.Status -ne 'OK' } | Format-Table Status, Problem, Class, FriendlyName, InstanceId -AutoSize | Out-String -Width 220

# The tone.
$tone = Start-Process $java -ArgumentList '-cp', $cp, 'Try', 'tone' -PassThru -NoNewWindow -RedirectStandardOutput C:\try\tone.txt -RedirectStandardError C:\try\tone.err
Start-Sleep 3
Get-Content C:\try\tone.txt, C:\try\tone.err

$see = @('glfw', 'sdl')
Try-It free - $see
Try-It boxed - $see
Try-Plain boxed $see

$hear = @('openal', 'javax')
$store = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone'
Try-It free - $hear
Try-It boxed - $hear
Try-Plain free $hear
Try-Plain boxed $hear
Get-ChildItem -Recurse $store | ForEach-Object { "$($_.Name) $($_.GetValueNames() | ForEach-Object { "$_=" + $_ })"; (Get-ItemProperty $_.PSPath).Value }
$own = "$store\NonPackaged\C:#try#jdk#bin#java.exe"
"==== this Java denied, by the list Windows keeps"
New-ItemProperty $own -Name Value -Value Deny -Force | Out-Null
Try-It boxed - $hear
Try-It free - $hear
Remove-ItemProperty $own -Name Value
"==== programs that are no apps denied"
New-ItemProperty "$store\NonPackaged" -Name Value -Value Deny -Force | Out-Null
Try-It boxed - $hear
Try-It free - $hear
$device = 'S-1-15-3-787448254-1207972858-3558633622-1059886964'
Try-It boxed $device $hear
New-ItemProperty "$store\NonPackaged" -Name Value -Value Allow -Force | Out-Null
Stop-Process -Id $pads.Id, $tone.Id -Force -ErrorAction SilentlyContinue
exit 0
