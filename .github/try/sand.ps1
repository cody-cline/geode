# Temporary: the sandbox's own tests, and what runs while they do.
$watch = Start-Job {
  while ($true) {
    $now = Get-Date -Format HH:mm:ss
    Get-CimInstance Win32_Process -Filter "Name like 'java%' or Name like 'sandbox-%' or Name like 'robocopy%'" | ForEach-Object { "$now $($_.ProcessId)<$($_.ParentProcessId) $($_.Name) cpu $([math]::Round(($_.KernelModeTime + $_.UserModeTime) / 1e7, 1)) threads $($_.ThreadCount) $("$($_.CommandLine)" -replace '^.*?sandbox-\S+', '' -replace '(\S{60})\S+', '$1..')" }
    Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | Where-Object { $_.LocalAddress -like '127.0.0.*' -or $_.LocalPort -gt 50000 } | ForEach-Object { "$now   listens $($_.LocalAddress):$($_.LocalPort) $($_.OwningProcess)" }
    Start-Sleep 4
  }
}
cargo test --no-default-features --test sandbox -- --test-threads=1 2>&1 | ForEach-Object { "$(Get-Date -Format HH:mm:ss) $_" }
$code = $LASTEXITCODE; Stop-Job $watch
"######## what ran"; Receive-Job $watch | Select-Object -Last 140
Get-MpComputerStatus -ErrorAction SilentlyContinue | Format-List RealTimeProtectionEnabled, AntivirusEnabled | Out-String
exit $code
