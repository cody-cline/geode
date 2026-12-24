# Temporary: an Xbox 360 controller holding A, and a DualShock 4 holding Cross, until stopped.
Add-Type -Path C:\vigem\client\lib\netstandard2.0\Nefarius.ViGEm.Client.dll
$bus = New-Object Nefarius.ViGEm.Client.ViGEmClient
$x = $bus.CreateXbox360Controller()
try { $x.Connect(); "xbox: there" } catch { "xbox: $($_.Exception.InnerException)"; $x = $null }
$d = $bus.CreateDualShock4Controller()
try { $d.Connect(); "dualshock: there" } catch { "dualshock: $($_.Exception.InnerException)"; $d = $null }
while ($true) {
  if ($x) {
    $x.SetButtonState([Nefarius.ViGEm.Client.Targets.Xbox360.Xbox360Button]::A, $true)
    $x.SetAxisValue([Nefarius.ViGEm.Client.Targets.Xbox360.Xbox360Axis]::LeftThumbX, [int16]20000)
  }
  if ($d) {
    $d.SetButtonState([Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4Button]::Cross, $true)
    $d.SetAxisValue([Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4Axis]::LeftThumbX, [byte]200)
  }
  Start-Sleep -Milliseconds 100
}
