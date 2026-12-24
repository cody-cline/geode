# Temporary: an Xbox 360 controller holding A, and a DualShock 4 holding Cross, until stopped.
$ErrorActionPreference = 'Stop'
Add-Type -Path C:\vigem\client\lib\netstandard2.0\Nefarius.ViGEm.Client.dll
$bus = New-Object Nefarius.ViGEm.Client.ViGEmClient
$x = $bus.CreateXbox360Controller()
$x.Connect()
$d = $bus.CreateDualShock4Controller()
$d.Connect()
"both are there"
while ($true) {
  $x.SetButtonState([Nefarius.ViGEm.Client.Targets.Xbox360.Xbox360Button]::A, $true)
  $x.SetAxisValue([Nefarius.ViGEm.Client.Targets.Xbox360.Xbox360Axis]::LeftThumbX, [int16]20000)
  $d.SetButtonState([Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4Button]::Cross, $true)
  $d.SetAxisValue([Nefarius.ViGEm.Client.Targets.DualShock4.DualShock4Axis]::LeftThumbX, [byte]200)
  Start-Sleep -Milliseconds 100
}
