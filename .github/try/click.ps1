. "$PSScriptRoot\native.ps1"
while ($true) {
  $w = [N]::FindWindowW($null, 'try')
  if ($w -ne 0 -and [N]::GetForegroundWindow() -ne $w) {
    [N]::SetCursorPos(400, 300) | Out-Null
    [N]::mouse_event(2, 0, 0, 0, 0); [N]::mouse_event(4, 0, 0, 0, 0)
  }
  Start-Sleep -Milliseconds 300
}
