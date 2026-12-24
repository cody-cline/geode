# Temporary: a controller pulled out and plugged in again, and three programs that look.
. "$PSScriptRoot\driver.ps1"
$exe = (Get-ChildItem target\debug -Recurse -Filter voice_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName
$pads = Start-Process pwsh -ArgumentList '-ExecutionPolicy', 'Bypass', '-File', "$PSScriptRoot\pads.ps1", '-Only', 'dualshock', '-Walk' -PassThru -NoNewWindow -RedirectStandardOutput C:\vigem\pads.txt -RedirectStandardError C:\vigem\pads.err
Start-Sleep 25
$all = foreach ($how in 'often1', 'often2', 'often3', 'seldom', 'heard1', 'heard2', 'heard3') { Start-Process $exe -ArgumentList 'wgi', $how -PassThru -NoNewWindow -RedirectStandardOutput "C:\vigem\$how.txt" }
$from = Get-Date; Start-Sleep 5
foreach ($n in 1..50) {
  New-Item C:\vigem\pull.txt | Out-Null; Start-Sleep 2
  Remove-Item C:\vigem\pull.txt; Start-Sleep 4
}
$all | ForEach-Object { $_.WaitForExit(60000) | Out-Null }
foreach ($how in 'often1', 'often2', 'often3', 'seldom', 'heard1', 'heard2', 'heard3') { "== $how"; Get-Content "C:\vigem\$how.txt" }
(Get-Content C:\vigem\pads.txt | Select-String 'plugged in').Count
Stop-Process -Id $pads.Id -Force
exit 0
