param([string]$Only = '', [switch]$Walk, [switch]$Every)
# Temporary: an Xbox 360 controller holding A, and a DualShock 4 holding Cross, until stopped.
Add-Type -Path C:\vigem\client\lib\netstandard2.0\Nefarius.ViGEm.Client.dll
$bus = New-Object Nefarius.ViGEm.Client.ViGEmClient
$x = $bus.CreateXbox360Controller()
try { if ($Only -eq 'dualshock') { throw 'not wanted' }; $x.Connect(); "xbox: there" } catch { "xbox: $($_.Exception.InnerException)"; $x = $null }
$d = $bus.CreateDualShock4Controller()
try { if ($Only -eq 'xbox') { throw 'not wanted' }; $d.Connect(); "dualshock: there" } catch { "dualshock: $($_.Exception.InnerException)"; $d = $null }
foreach ($one in $d, $x) { if ($one) { Register-ObjectEvent $one FeedbackReceived -Action { Add-Content C:\vigem\shakes.txt "$(Get-Date -Format HH:mm:ss.fff) strong $($EventArgs.LargeMotor) weak $($EventArgs.SmallMotor)" } | Out-Null } }
$n = 0
if ($Every) {
  # Each control of a DualShock 4 by itself, for half a second, and then it is pulled out for a while.
  $B = [Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4Button]; $S = [Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4Slider]
  $H = [Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4DPadDirection]; $Ax = [Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4Axis]
  $none = $H::None
  while ($true) {
    foreach ($one in 'Cross', 'Circle', 'Square', 'Triangle', 'ShoulderLeft', 'ShoulderRight', 'Share', 'Options', 'ThumbLeft', 'ThumbRight') {
      $d.SetButtonState($B::$one, $true); Start-Sleep -Milliseconds 500; $d.SetButtonState($B::$one, $false); Start-Sleep -Milliseconds 250
    }
    foreach ($one in 'North', 'Northeast', 'East', 'Southeast', 'South', 'Southwest', 'West', 'Northwest') {
      $d.SetDPadDirection($H::$one); Start-Sleep -Milliseconds 500; $d.SetDPadDirection($none); Start-Sleep -Milliseconds 250
    }
    foreach ($one in 'LeftThumbX', 'LeftThumbY', 'RightThumbX', 'RightThumbY') { foreach ($to in 0, 64, 192, 255) {
      $d.SetAxisValue($Ax::$one, [byte]$to); Start-Sleep -Milliseconds 500; $d.SetAxisValue($Ax::$one, [byte]128); Start-Sleep -Milliseconds 250
    } }
    foreach ($one in 'LeftTrigger', 'RightTrigger') { foreach ($to in 10, 128, 255) {
      $d.SetSliderValue($S::$one, [byte]$to); Start-Sleep -Milliseconds 500; $d.SetSliderValue($S::$one, [byte]0); Start-Sleep -Milliseconds 250
    } }
    $n++; "round $n"
    if ($n % 2 -eq 0) { $d.Disconnect(); Start-Sleep 4; $d.Connect(); Start-Sleep 3 }
  }
}
while ($true) {
  # Pulled out for as long as that file is there.
  if ((Test-Path C:\vigem\pull.txt) -and -not $pulled) { $d.Disconnect(); $pulled = $true; "$([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() % 1000000) pulled out" }
  if ($pulled) { if (Test-Path C:\vigem\pull.txt) { Start-Sleep -Milliseconds 100; continue }; $d.Connect(); $pulled = $false; "$([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() % 1000000) plugged in" }
  # Pressed for half a second and let go for half a second, and the stick moves.
  $down = ($n % 10) -lt 5; $stick = if ($down) { 20000 } else { -20000 }; $n++
  if ($Walk) { $down = $false; $stick = 0 }
  if ($x) {
    $x.SetButtonState([Nefarius.ViGEm.Client.Targets.Xbox360.Xbox360Button]::A, $down)
    $x.SetAxisValue([Nefarius.ViGEm.Client.Targets.Xbox360.Xbox360Axis]::LeftThumbX, [int16]$stick)
  }
  if ($d) {
    $d.SetButtonState([Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4Button]::Cross, $down)
    $d.SetAxisValue([Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4Axis]::LeftThumbX, [byte](128 + $stick / 256))
  }
  if ($Walk) {
    # Walks: forward for three seconds, then stands for three.
    $go = ($n % 60) -lt 30
    if ($x) { $x.SetAxisValue([Nefarius.ViGEm.Client.Targets.Xbox360.Xbox360Axis]::LeftThumbY, [int16]$(if ($go) { 32000 } else { 0 })) }
    if ($d) { $d.SetAxisValue([Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4Axis]::LeftThumbY, [byte]$(if ($go) { 0 } else { 128 })) }
  }
  if ($n % 50 -eq 0) { "$n $down $stick" }
  Start-Sleep -Milliseconds 100
}
