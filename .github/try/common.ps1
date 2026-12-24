$ProgressPreference = 'SilentlyContinue'
New-Item -ItemType Directory -Force C:\t\shots | Out-Null
$fw = New-Object -ComObject HNetCfg.FwMgr
function Allowed($exe, $port) {
  $a = $null; $r = $null
  try { $fw.IsPortAllowed($exe, 2, $port, '', 6, [ref]$a, [ref]$r) } catch { return "error $_" }
  "allowed=$a restricted=$r"
}
function Rules($exe) {
  $f = @(Get-NetFirewallApplicationFilter -PolicyStore ActiveStore | Where-Object Program -like "*$exe*")
  if (!$f) { "  rules: none for $exe" }
  foreach ($one in $f) {
    $r = $one | Get-NetFirewallRule
    $p = $r | Get-NetFirewallPortFilter
    "  rule: $($r.Name) | $($r.DisplayName) | $($r.Direction) $($r.Action) enabled=$($r.Enabled) profile=$($r.Profile) $($p.Protocol) $($p.LocalPort) edge=$($r.EdgeTraversalPolicy) owner=$($r.Owner) package=$($one.Package) store=$($r.PolicyStoreSourceType) | $($one.Program)"
  }
}
$script:since = Get-Date
function Events {
  Get-WinEvent -FilterHashtable @{ LogName = 'Microsoft-Windows-Windows Firewall With Advanced Security/Firewall'; StartTime = $script:since } -ErrorAction SilentlyContinue |
    Sort-Object TimeCreated | ForEach-Object { "  event $($_.Id): " + (($_.Message -replace '\s+', ' ')[0..260] -join '') }
  $script:since = Get-Date
}
function Shot($name) {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  try {
    $b = [System.Windows.Forms.SystemInformation]::VirtualScreen
    $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    [System.Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $i.Save("C:\t\shots\$name.png"); "  shot $name $($b.Width)x$($b.Height)"
  } catch { "  shot failed: $_" }
}
function Questions {
  Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -match 'FirewallControlPanel|ShowNotificationDialog|FirewallUX' } |
    ForEach-Object { "  question: $($_.ProcessId) session $($_.SessionId) $($_.CommandLine)" }
}
function EndQuestions {
  Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -match 'FirewallControlPanel|ShowNotificationDialog|FirewallUX' } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
}

function Other($port) { # from another computer, which a container on Docker's network is one of
  $o = docker run --rm "mcr.microsoft.com/windows/nanoserver:$tag" curl.exe -s -S --http0.9 --max-time 6 "http://${nat}:$port/" 2>&1
  "  from another machine: $o"
}
