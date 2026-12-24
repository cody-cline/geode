# Temporary: a sound card and two controllers that are not there, and who sees them.
param([string]$Only = '', [switch]$Every, [switch]$Raw)
$ErrorActionPreference = 'Continue'
. "$PSScriptRoot\native.ps1"
$arm = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64'
Get-ChildItem env:JAVA_HOME* | ForEach-Object { "$($_.Name) $($_.Value)" }
$jdk = (Get-ChildItem env:JAVA_HOME_21* | Select-Object -First 1).Value
$arch = if ((& "$jdk\bin\java.exe" -XshowSettings:properties -version 2>&1 | Out-String) -match 'os.arch = aarch64') { '-arm64' } else { '' }
"jdk $jdk $arch"; [Environment]::OSVersion.VersionString; (Get-ComputerInfo OsName, OsBuildNumber | Out-String).Trim()
$lib = 'C:\try\lib'
mkdir $lib, C:\try\own, C:\vigem | Out-Null
Copy-Item -Recurse $jdk C:\try\jdk
$java = 'C:\try\jdk\bin\java.exe'
foreach ($one in 'lwjgl', 'lwjgl-openal', 'lwjgl-glfw', 'lwjgl-sdl') {
  foreach ($kind in '', "-natives-windows$arch") {
    Invoke-WebRequest "https://repo1.maven.org/maven2/org/lwjgl/$one/3.4.3/$one-3.4.3$kind.jar" -OutFile "$lib\$one$kind.jar"
  }
}
& C:\try\jdk\bin\javac.exe -cp "$lib\*" -d $lib ..\.github\try\Try.java ..\.github\try\Udp.java
$cp = "$lib;" + ((Get-ChildItem $lib -Filter *.jar).FullName -join ';')
Copy-Item (Get-ChildItem target\debug -Recurse -Filter voice_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName C:\try\voice_try.exe
$exe = 'C:\try\voice_try.exe'
icacls C:\try /grant "${env:USERNAME}:(OI)(CI)F" /T /Q | Out-Null
function Try-It($how, $caps, $what) {
  "---- $how caps $caps"
  Set-Content C:\try\lib\args.txt "-cp `"$($cp -replace '\\', '/')`" $extra Try $($what -join ' ')"
  & $exe $how $caps $java $lib C:\try\own '@C:\try\lib\args.txt' 2>&1 | ForEach-Object { "$_" } | Select-String -NotMatch 'mixer|Sharing is only|^\s+at '
}
# The same by somebody with no rights over this computer.
$plain = 0
function Try-Plain($how, $caps, $what) {
  "---- $how caps $caps, no administrator"
  $script:plain++
  $out = "C:\try\plain$plain.txt"
  Set-Content "C:\try\plain$plain.cmd" "@echo off`r`nwhoami /groups | findstr /c:`"Mandatory Label`" /c:`"BUILTIN\Administrators`" > $out`r`n$exe $how $caps $java $lib C:\try\plainown @C:\try\lib\args.txt >> $out 2>&1"
  Set-Content C:\try\lib\args.txt "-cp `"$($cp -replace '\\', '/')`" $extra Try $($what -join ' ')"
  [N]::Plain("cmd.exe /c C:\try\plain$plain.cmd", 90000)
  Get-Content $out | Select-String -NotMatch 'mixer|Sharing is only|^\s+at '
}

# The controllers.
. "$PSScriptRoot\driver.ps1"
# The client has no library for ARM, where the others are run as well.
$shell = if ($arm) { 'C:\Windows\SysWOW64\WindowsPowerShell\v1.0\powershell.exe' } else { 'pwsh' }
$how = @('-ExecutionPolicy', 'Bypass', '-File', "$PSScriptRoot\pads.ps1", '-Only', $(if ($Only) { $Only } elseif ($Every) { 'dualshock' } else { 'both' }))
if ($Every) { $how += '-Every' }
$pads = Start-Process $shell -ArgumentList $how -PassThru -NoNewWindow -RedirectStandardOutput C:\vigem\pads.txt -RedirectStandardError C:\vigem\pads.err
Start-Sleep 40
Get-Content C:\vigem\pads.txt, C:\vigem\pads.err
Get-PnpDevice -PresentOnly | Where-Object { $_.FriendlyName -match 'ViGEm|Xbox|Wireless|game|HID|Virtual' -or $_.InstanceId -match 'VID_045E|VID_054C' -or $_.Status -ne 'OK' } | Format-Table Status, Problem, Class, FriendlyName, InstanceId -AutoSize | Out-String -Width 220

# The tone.
$tone = Start-Process $java -ArgumentList '-cp', $cp, 'Try', 'tone' -PassThru -NoNewWindow -RedirectStandardOutput C:\try\tone.txt -RedirectStandardError C:\try\tone.err
Start-Sleep 3
Get-Content C:\try\tone.txt, C:\try\tone.err

$extra = '-Dwindow=true'
"==== who may open what"
$hidgame = @()
foreach ($kind in '{4d1e55b2-f16f-11cf-88cb-001111000030}', '{ec87f1e3-c13b-4100-b5f7-8b84d54260cb}') {
  foreach ($path in [N]::Paths($kind)) { "$path"; "    $([N]::Who($path))"; if ($path -match '05c4|028e') { $hidgame += $path } }
}
# Clicks on the window of whoever is being tried, as a player does.
$click = Start-Process pwsh -ArgumentList '-Command', '. D:\a\geode\geode\.github\try\click.ps1' -PassThru -WindowStyle Hidden
if ($Only -eq 'dualshock') {
  $vs = & 'C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe' -latest -property installationPath
  cmd /c "`"$vs\VC\Auxiliary\Build\vcvars64.bat`" >nul && cl /nologo /std:c++20 /EHsc /O1 /MT /Fo:C:\try\ /Fe:C:\try\lib\pads.exe ..\.github\try\pads.cpp windowsapp.lib user32.lib hid.lib cfgmgr32.lib dinput8.lib dxguid.lib psapi.lib" 2>&1 | Select-Object -Last 8
  "######## with no window, and another in front"
  $front = Start-Process C:\try\lib\pads.exe -PassThru -RedirectStandardOutput C:\try\front.txt; Start-Sleep 5
  & C:\try\lib\pads.exe back; $front.WaitForExit(60000) | Out-Null
  "######## SDL and a joystick that is not there"
  Invoke-WebRequest https://repo1.maven.org/maven2/net/java/dev/jna/jna/5.14.0/jna-5.14.0.jar -OutFile "$lib\jna.jar"
  Invoke-WebRequest https://cdn.modrinth.com/data/DOUdJVEm/versions/y9bu5RxH/controlify-3.0.1%2Blts%2B1.21.1-fabric.jar -OutFile C:\try\c3.zip
  Invoke-WebRequest https://cdn.modrinth.com/data/DOUdJVEm/versions/1u3hz6Zk/controlify-4.1.0%2Bmc26.4-universal.jar -OutFile C:\try\c4.zip
  foreach ($one in 'c3', 'c4') { Expand-Archive "C:\try\$one.zip" "C:\try\$one"; Copy-Item "C:\try\$one\win32-x86-64\SDL3.dll" "$lib\$one.dll" }
  & C:\try\jdk\bin\javac.exe -cp "$lib\jna.jar" -d $lib ..\.github\try\virt\Virt.java
  foreach ($how in 'free', 'boxed') { "-- $how"; & $exe $how - $java $lib C:\try\own -cp "$lib;$lib\jna.jar" Virt "$lib\c3.dll" "$lib\c4.dll" 2>&1 | ForEach-Object { "$_" } | Select-String -NotMatch 'WARNING' }
  Get-Service *gip*, *gameinput*, *xb* | Format-Table Name, Status, StartType | Out-String
  Stop-Process -Id $pads.Id, $tone.Id, $click.Id -Force -ErrorAction SilentlyContinue
  exit 0
}
if ($Only) {
  Get-Service *gip*, *gameinput*, *xb* -ErrorAction SilentlyContinue | Format-Table Name, Status, StartType | Out-String
  Get-Process explorer, dwm, ShellExperienceHost, StartMenuExperienceHost -ErrorAction SilentlyContinue | Format-Table Name, SessionId | Out-String
  foreach ($round in 1, 2) {
    "==== round $round"
    Try-It free - @('xinput', 'glfw')
    Try-It boxed - @('xinput', 'glfw')
    "== as it is"
    Try-It free - @(, 'sdl')
    $env:SDL_JOYSTICK_WGI = '1'; $env:SDL_XINPUT_ENABLED = '0'
    "== as Geode tells it"
    Try-It free - @(, 'sdl')
    Try-It boxed - @(, 'sdl')
    Try-Plain boxed - @('sdl')
    $env:SDL_JOYSTICK_HIDAPI = '0'; $env:SDL_JOYSTICK_DIRECTINPUT = '0'; $env:SDL_JOYSTICK_RAWINPUT = '0'
    "== only WGI"
    Try-It free - @(, 'sdl')
    Try-It boxed - @(, 'sdl')
    Remove-Item env:SDL_JOYSTICK_WGI, env:SDL_XINPUT_ENABLED, env:SDL_JOYSTICK_HIDAPI, env:SDL_JOYSTICK_DIRECTINPUT, env:SDL_JOYSTICK_RAWINPUT
    if ($round -eq 1) {
      Get-Service *gip*, *gameinput* | ForEach-Object { Set-Service $_.Name -StartupType Manual -ErrorAction Continue; Start-Service $_.Name -ErrorAction Continue }
      Start-Sleep 5
      Get-Service *gip*, *gameinput* | Format-Table Name, Status, StartType | Out-String
    }
  }
  Stop-Process -Id $pads.Id, $tone.Id, $click.Id -Force -ErrorAction SilentlyContinue
  exit 0
}
if ($Every) {
  $versions = @{}
  foreach ($v in '3.1.6', '3.2.2', '3.3.1', '3.3.3', '3.4.3') {
    $at = "$lib\$v"; mkdir $at | Out-Null
    foreach ($one in 'lwjgl', 'lwjgl-glfw') { foreach ($kind in '', '-natives-windows') { Invoke-WebRequest "https://repo1.maven.org/maven2/org/lwjgl/$one/$v/$one-$v$kind.jar" -OutFile "$at\$one$kind.jar" } }
    if ($v -eq '3.1.6') { & C:\try\jdk\bin\javac.exe -cp "$at\*" -d $lib ..\.github\try\Reads.java }
  }
  function Read-It($how, $v) {
    "---- $how LWJGL $v"
    $jars = "$lib;" + ((Get-ChildItem "$lib\$v" -Filter *.jar).FullName -join ';')
    Set-Content C:\try\lib\args.txt "-cp `"$($jars -replace '\\', '/')`" Reads 75"
    & $exe $how - $java $lib C:\try\own '@C:\try\lib\args.txt' 2>&1 | ForEach-Object { "$_" } | Select-String -NotMatch 'Sharing is only|^\s+at |WARNING'
  }
  if ($Raw) { $extra = '-Dwindow=true -Dlong=40'; Try-It boxed - @('xinput'); exit 0 }
  Read-It free 3.3.3
  foreach ($v in '3.3.3', '3.1.6', '3.2.2', '3.3.1', '3.4.3') { Read-It boxed $v }
  Read-It free 3.3.3
  "==== LWJGL 2"
  $at = "$lib\2"; mkdir $at | Out-Null
  foreach ($jar in 'org/lwjgl/lwjgl/lwjgl/2.9.4-nightly-20150209/lwjgl-2.9.4-nightly-20150209.jar', 'org/lwjgl/lwjgl/lwjgl_util/2.9.4-nightly-20150209/lwjgl_util-2.9.4-nightly-20150209.jar', 'net/java/jinput/jinput/2.0.5/jinput-2.0.5.jar', 'net/java/jutils/jutils/1.0.0/jutils-1.0.0.jar') { Invoke-WebRequest "https://libraries.minecraft.net/$jar" -OutFile "$at\$(Split-Path $jar -Leaf)" }
  foreach ($jar in 'org/lwjgl/lwjgl/lwjgl-platform/2.9.4-nightly-20150209/lwjgl-platform-2.9.4-nightly-20150209-natives-windows.jar', 'net/java/jinput/jinput-platform/2.0.5/jinput-platform-2.0.5-natives-windows.jar') { Invoke-WebRequest "https://libraries.minecraft.net/$jar" -OutFile C:\try\n.zip; Expand-Archive C:\try\n.zip "$at\natives" -Force }
  & C:\try\jdk\bin\javac.exe -cp "$at\*" -d $lib ..\.github\try\Old.java
  $jars = "$lib;" + ((Get-ChildItem $at -Filter *.jar).FullName -join ';')
  Set-Content C:\try\lib\args.txt "-cp `"$($jars -replace '\\', '/')`" `"-Djava.library.path=$("$at\natives" -replace '\\', '/')`" Old"
  foreach ($how in 'free', 'boxed') { "---- $how"; & $exe $how - $java $lib C:\try\own '@C:\try\lib\args.txt' 2>&1 | ForEach-Object { "$_" } }
  Stop-Process -Id $pads.Id, $tone.Id, $click.Id -Force -ErrorAction SilentlyContinue
  exit 0
}
"==== one after another in one program"
Try-It free - @('glfw', 'xinput')
Try-It boxed - @('glfw', 'xinput')
"==== the other way round"
Try-It boxed - @('xinput', 'glfw')
"==== who else hears"
Try-It server - @('javax', 'openal')
"==== datagrams to and from a server on this computer"
$echo = Start-Job { $u = [Net.Sockets.UdpClient]::new([Net.IPEndPoint]::new([Net.IPAddress]::Any, 24454)); while ($true) { $w = [Net.IPEndPoint]::new(0, 0); $d = $u.Receive([ref]$w); $b = [Text.Encoding]::ASCII.GetBytes('outside ') + $d; [void]$u.Send($b, $b.Length, $w) } }
Start-Sleep 3
Set-Content C:\try\lib\udp.txt "-cp `"$($cp -replace '\\', '/')`" Udp 24454"
foreach ($i in 1..3) { "-- boxed $i"; & $exe boxed - $java $lib C:\try\own '@C:\try\lib\udp.txt' 2>&1 | ForEach-Object { "$_" } }
"-- free"; & $exe free - $java $lib C:\try\own '@C:\try\lib\udp.txt' 2>&1 | ForEach-Object { "$_" }
Stop-Job $echo
"==== SDL as it is"
Try-It free - @(, 'sdl')
Try-It boxed - @(, 'sdl')
"==== SDL told of WGI"
$env:SDL_JOYSTICK_WGI = '1'
Try-It boxed - @(, 'sdl')
"==== SDL told of WGI and not XInput"
$env:SDL_XINPUT_ENABLED = '0'
Try-It free - @(, 'sdl')
Try-It boxed - @(, 'sdl')
Try-Plain boxed - @('sdl')
Remove-Item env:SDL_XINPUT_ENABLED, env:SDL_JOYSTICK_WGI
Stop-Process -Id $pads.Id, $tone.Id, $click.Id -Force -ErrorAction SilentlyContinue
exit 0
