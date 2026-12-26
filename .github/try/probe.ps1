# A few connections inside Geode's sandbox, right when it starts and a little later, by a program that Windows' firewall has a rule against and by one that it has none for.
# Opens no window, needs no administrator, and nothing outside the sandbox listens to other computers. Writes probe.txt beside itself.
param([string]$Blocked = "$PSScriptRoot\..\again\sandbox-test.exe")
$here = $PSScriptRoot; $env:GEODE_HOME = "$here\work"
New-Item -ItemType Directory -Force "$here\free", $env:GEODE_HOME, (Split-Path $Blocked) | Out-Null
& {
  "Windows $([Environment]::OSVersion.Version), $((Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion').UBR), began $(Get-Date -Format HH:mm:ss)"
  foreach ($how in 'was', 'slow', 'fixed') {
    foreach ($one in "$here\free\geode-probe.exe", $Blocked) {
      Copy-Item "$here\$how.exe" $one -Force
      "#### $how, $(if ($one -eq $Blocked) { 'with a rule against it' } else { 'with no rule' }), $(Get-Date -Format HH:mm:ss)"
      & $one race 5 2>&1 | ForEach-Object { "$_" }
    }
  }
  "#### over, $(Get-Date -Format HH:mm:ss)"
} | Tee-Object "$here\probe.txt"
