# Temporary: a controller pulled out and plugged in again, and three programs that look.
. "$PSScriptRoot\driver.ps1"
$exe = (Get-ChildItem target\debug -Recurse -Filter voice_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName
$pads = Start-Process pwsh -ArgumentList '-ExecutionPolicy', 'Bypass', '-File', "$PSScriptRoot\pads.ps1", '-Only', 'dualshock', '-Walk' -PassThru -NoNewWindow -RedirectStandardOutput C:\vigem\pads.txt -RedirectStandardError C:\vigem\pads.err
Start-Sleep 25
$all = foreach ($how in 'often', 'seldom', 'heard') { Start-Process $exe -ArgumentList 'wgi', $how -PassThru -NoNewWindow -RedirectStandardOutput "C:\vigem\$how.txt" }
$from = Get-Date; Start-Sleep 5
foreach ($out in 5, 5, 5, 5, 1, 1, 1, 0.3, 0.3, 5) {
  "$([int]((Get-Date) - $from).TotalSeconds) out for $out"; New-Item C:\vigem\pull.txt | Out-Null; Start-Sleep $out
  Remove-Item C:\vigem\pull.txt; Start-Sleep 11
}
$all | ForEach-Object { $_.WaitForExit(60000) | Out-Null }
foreach ($how in 'often', 'seldom', 'heard') { "== $how"; Get-Content "C:\vigem\$how.txt" }
Get-Content C:\vigem\pads.txt, C:\vigem\pads.err | Select-String -NotMatch 'True|False'
Stop-Process -Id $pads.Id -Force
exit 0
