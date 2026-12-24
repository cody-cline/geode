# Temporary: a Java server that talks to itself, in a server's sandbox and out of it. And what this Windows has for controllers.
$ErrorActionPreference = 'Continue'
"$([Environment]::OSVersion.VersionString) $((Get-CimInstance Win32_OperatingSystem).Caption)"
Get-Service *gip*, *gameinput*, *xb*, *DeviceAssoc*, *hidserv*, *Broker* -ErrorAction SilentlyContinue | Format-Table Name, DisplayName, Status, StartType -AutoSize | Out-String -Width 160
Get-ChildItem C:\Windows\System32\GameInput*, C:\Windows\System32\Windows.Gaming.Input*, C:\Windows\System32\xinput*, 'C:\Program Files*\Microsoft GameInput' -Recurse -ErrorAction SilentlyContinue | ForEach-Object { "$($_.FullName) $($_.Length) $($_.VersionInfo.ProductVersion)" }
Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\WindowsRuntime\ActivatableClassId\Windows.Gaming.Input.RawGameController' -ErrorAction SilentlyContinue | Format-List | Out-String
if ([Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64') { exit 0 }
mkdir C:\try\cls, C:\try\own, C:\try\lib -Force | Out-Null
$exe = 'C:\try\voice_try.exe'
Copy-Item (Get-ChildItem target\debug -Recurse -Filter voice_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName $exe
$n = 0
foreach ($one in $env:JAVA_HOME_8_X64, $env:JAVA_HOME_21_X64, $env:JAVA_HOME_25_X64) {
  if (-not $one) { continue }
  $n++; Copy-Item -Recurse $one "C:\try\jdk$n"
  if ($n -eq 1) { & "C:\try\jdk$n\bin\javac.exe" -d C:\try\cls ..\.github\try\Own.java; Copy-Item C:\try\cls\*.class C:\try\lib; Copy-Item C:\Windows\System32\curl.exe C:\try\lib }
  icacls C:\try /grant "${env:USERNAME}:(OI)(CI)F" /T /Q | Out-Null
  foreach ($how in 'free', 'server') { "######## $how, $one"; & $exe $how - "C:\try\jdk$n\bin\java.exe" C:\try\lib "C:\try\own" -cp C:\try\lib '-Dcurl=C:\Windows\System32\curl.exe' Own 2>&1 | ForEach-Object { "$_" } }
}
exit 0
