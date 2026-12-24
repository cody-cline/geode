# Temporary: worlds open to LAN, with a container of Docker's as the other computer.
$ErrorActionPreference = 'Continue'
mkdir C:\try\lib, C:\try\own, C:\t\shots -Force | Out-Null
Get-Content "$PSScriptRoot\common.ps1" -Raw | Invoke-Expression
$tag = 'ltsc2025'
$jdk = (Get-ChildItem env:JAVA_HOME_21* | Select-Object -First 1).Value
Copy-Item -Recurse $jdk C:\try\jdk
& C:\try\jdk\bin\javac.exe -d C:\try\lib "$PSScriptRoot\Lan.java"
$exe = 'C:\try\voice_try.exe'
Copy-Item (Get-ChildItem target\debug -Recurse -Filter voice_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName $exe
foreach ($i in 1..10) { Start-Service docker -ErrorAction SilentlyContinue; docker version --format '{{.Server.Version}}' 2>&1; if ($?) { break }; Start-Sleep 6 }
$nat = (Get-NetIPAddress -AddressFamily IPv4 | Where-Object InterfaceAlias -Match 'nat').IPAddress; "nat $nat"
docker pull -q "mcr.microsoft.com/windows/nanoserver:$tag"
# Whatever listens for a group does so on the way to the other computer.
New-NetRoute -DestinationPrefix 224.0.2.60/32 -InterfaceAlias (Get-NetIPAddress -IPAddress $nat).InterfaceAlias -NextHop 0.0.0.0 | Out-Null
Set-NetFirewallProfile -All -Enabled True -NotifyOnListen True
Get-NetConnectionProfile | Format-Table InterfaceAlias, NetworkCategory
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class Mouse {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e);
  public static void Click(int x, int y) { SetCursorPos(x, y); System.Threading.Thread.Sleep(300); mouse_event(2,0,0,0,UIntPtr.Zero); System.Threading.Thread.Sleep(80); mouse_event(4,0,0,0,UIntPtr.Zero); }
}
"@
function Press { [Mouse]::Click(411, 527); Start-Sleep 4 }
function Elsewhere($words) { docker run --rm -v C:\try:C:\try "mcr.microsoft.com/windows/nanoserver:$tag" C:\try\jdk\bin\java.exe -cp C:\try\lib Lan @words 2>&1 | ForEach-Object { "$_" } }
function Hear($how, $java) {
  $say = Start-Job { param($tag, $nat) docker run --rm -v C:\try:C:\try "mcr.microsoft.com/windows/nanoserver:$tag" C:\try\jdk\bin\java.exe -cp C:\try\lib Lan say 45 $nat 2>&1 } -ArgumentList $tag, $nat
  Start-Sleep 12
  "  $how hears:"
  & $exe $how - $java C:\try\lib C:\try\own -cp C:\try\lib Lan hear 12 2>&1 | ForEach-Object { "  $_" } | Select-String 'HEARD|joined|rror|xception'
  Receive-Job $say -Wait | ForEach-Object { "  $_" }
}
$java = 'C:\try\jdk\bin\java.exe'
"=== with no answer yet"
Hear boxed $java
Questions; Rules 'try\jdk\bin\java.exe'
"=== the same outside a sandbox"
Hear free $java
Questions; Shot free; Rules 'try\jdk\bin\java.exe'
Press; Shot pressed; Questions; Rules 'try\jdk\bin\java.exe'
"=== after Allow"
Hear boxed $java
Hear free $java
exit 0
