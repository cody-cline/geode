# Temporary: the real game's Multiplayer screen, and a world of its own open to LAN, with a container of Docker's as the other computer.
$ErrorActionPreference = 'Continue'
mkdir C:\try\lib, C:\try\own, C:\t\shots -Force | Out-Null
Get-Content "$PSScriptRoot\common.ps1" -Raw | Invoke-Expression
$tag = 'ltsc2025'
$jdk = (Get-ChildItem env:JAVA_HOME_21* | Select-Object -First 1).Value
Copy-Item -Recurse $jdk C:\try\jdk
& C:\try\jdk\bin\javac.exe -d C:\try\lib "$PSScriptRoot\Lan.java"
$exe = 'C:\try\game_try.exe'
Copy-Item (Get-ChildItem target\debug -Recurse -Filter game_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName $exe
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
$env:NAT = $nat; $env:GEODE_HOME = 'C:\try\geode'
# Adoptium answers nobody today, and this machine has its Javas already.
foreach ($v in 8, 17, 21, 25) {
  $from = [Environment]::GetEnvironmentVariable("JAVA_HOME_${v}_X64"); $to = "$env:GEODE_HOME\java\temurin-$v"
  if ($from -and -not (Test-Path $to)) { mkdir "$env:GEODE_HOME\java" -Force | Out-Null; Copy-Item -Recurse $from $to; '' | Set-Content "$to\.geode-unpacked"; "own Java $v" }
}
mkdir C:\mesa, C:\mesa7z -Force | Out-Null
gh release download 26.3.2 --repo pal1000/mesa-dist-win --pattern mesa3d-26.3.2-release-msvc.7z --dir C:\mesa7z
if ((Get-FileHash C:\mesa7z\mesa3d-26.3.2-release-msvc.7z).Hash -ne 'C84F03AB5732298821E9D72C9D459F5301A1F1A98CE9A195F0E5FABFC8056D08') { throw 'not that Mesa' }
7z x -y C:\mesa7z\mesa3d-26.3.2-release-msvc.7z -oC:\mesa7z\out | Out-Null
foreach ($one in 'opengl32.dll', 'libgallium_wgl.dll', 'dxil.dll') { Copy-Item "C:\mesa7z\out\x64\$one" C:\mesa }
$env:GEODE_TEST_MESA = 'C:\mesa'; $env:GALLIUM_DRIVER = 'llvmpipe'
Copy-Item -Recurse "$PSScriptRoot\scripts" C:\try\scripts -Force
Copy-Item "$PSScriptRoot\common.ps1" C:\try\
Remove-Item C:\try\geode -Recurse -Force -ErrorAction SilentlyContinue
& $exe C:\try\scripts\lan-real.txt C:\out\lan-real 2>&1 | ForEach-Object { "$_" }
"=== the rules at the end"
Get-NetFirewallApplicationFilter -PolicyStore ActiveStore | Where-Object Program -like '*try*geode*java*' | ForEach-Object { $r = $_ | Get-NetFirewallRule; "$($r.DisplayName) $($r.Direction) $($r.Action) $($r.Profile) $($_.Program) package=$($_.Package)" }
exit 0
