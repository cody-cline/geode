# Temporary: a rule that blocks a program, as Windows makes one when it asks, and what still works on this same computer.
$ErrorActionPreference = 'Continue'
mkdir C:\try -Force | Out-Null
foreach ($one in 'block_try', 'sandbox') { Copy-Item (Get-ChildItem target\debug -Recurse -Filter "$one-*.exe" | Sort-Object LastWriteTime | Select-Object -Last 1).FullName "C:\try\$one.exe" }
Copy-Item C:\try\block_try.exe C:\try\javalike.exe
"firewall as it comes"; Get-NetFirewallProfile | Format-Table Name, Enabled, DefaultInboundAction, NotifyOnListen
function Block($exe) { foreach ($p in 'TCP', 'UDP') { New-NetFirewallRule -DisplayName "try $exe" -Direction Inbound -Program "C:\try\$exe.exe" -Protocol $p -Action Block -Profile Any | Out-Null } }
function Clear-Rules { Get-NetFirewallApplicationFilter | Where-Object Program -like 'C:\try\*' | Get-NetFirewallRule | Remove-NetFirewallRule }
Set-NetFirewallProfile -All -Enabled True -DefaultInboundAction Block -NotifyOnListen False
"######## firewall on, no rule"; C:\try\block_try.exe 2>&1
"######## java blocked"; Block javalike; C:\try\block_try.exe 2>&1
"######## geode blocked"; Clear-Rules; Block block_try; C:\try\block_try.exe 2>&1
"######## the usual test, no rule"; Clear-Rules; $env:JAVA_HOME_21_X64 = ''; C:\try\sandbox.exe 2>&1 | Select-Object -Last 12
"######## the usual test, blocked"; Block sandbox; C:\try\sandbox.exe 2>&1 | Select-Object -Last 12
"######## the usual test, no rule at first, and Windows asks"; Clear-Rules; Set-NetFirewallProfile -All -NotifyOnListen True; C:\try\sandbox.exe 2>&1 | Select-Object -Last 12
Get-NetFirewallApplicationFilter | Where-Object Program -like 'C:\try\*' | ForEach-Object { $r = $_ | Get-NetFirewallRule; "$($r.DisplayName) $($r.Direction) $($r.Action) $($r.Profile) $($_.Program)" }
exit 0
