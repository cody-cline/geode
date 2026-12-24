param([string]$Only = '', [switch]$Walk)
# Temporary: an Xbox 360 controller holding A, and a DualShock 4 holding Cross, until stopped.
Add-Type -Path C:\vigem\client\lib\netstandard2.0\Nefarius.ViGEm.Client.dll
$bus = New-Object Nefarius.ViGEm.Client.ViGEmClient
$x = $bus.CreateXbox360Controller()
try { if ($Only -eq 'dualshock') { throw 'not wanted' }; $x.Connect(); "xbox: there" } catch { "xbox: $($_.Exception.InnerException)"; $x = $null }
$d = $bus.CreateDualShock4Controller()
try { if ($Only -eq 'xbox') { throw 'not wanted' }; $d.Connect(); "dualshock: there" } catch { "dualshock: $($_.Exception.InnerException)"; $d = $null }
$n = 0
while ($true) {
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
