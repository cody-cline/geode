# Temporary: the laptop kit from start to finish, on a machine with no graphics card and the firewall of somebody's own PC.
$ErrorActionPreference = 'Continue'; $ProgressPreference = 'SilentlyContinue'
mkdir C:\mesa, C:\mesa7z, C:\shots -Force | Out-Null
gh release download 26.3.2 --repo pal1000/mesa-dist-win --pattern mesa3d-26.3.2-release-msvc.7z --dir C:\mesa7z
if ((Get-FileHash C:\mesa7z\mesa3d-26.3.2-release-msvc.7z).Hash -ne 'C84F03AB5732298821E9D72C9D459F5301A1F1A98CE9A195F0E5FABFC8056D08') { throw 'not that Mesa' }
7z x -y C:\mesa7z\mesa3d-26.3.2-release-msvc.7z -oC:\mesa7z\out | Out-Null
foreach ($one in 'opengl32.dll', 'libgallium_wgl.dll', 'dxil.dll') { Copy-Item "C:\mesa7z\out\x64\$one" C:\mesa -ErrorAction Continue }
$env:GEODE_TEST_MESA = 'C:\mesa'; $env:GALLIUM_DRIVER = 'llvmpipe'
Set-NetFirewallProfile -All -Enabled True -DefaultInboundAction Block -NotifyOnListen True
$shots = Start-Job {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  while ($true) {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height; $g = [System.Drawing.Graphics]::FromImage($i)
    try { $g.CopyFromScreen(0, 0, 0, 0, $i.Size); $i.Save("C:\shots\$(Get-Date -Format HHmmss).png") } catch { "$_" }
    Start-Sleep 8
  }
}
Remove-Item env:GITHUB_ACTIONS
cmd /c C:\kit\test.cmd
"exit $LASTEXITCODE"; Stop-Job $shots
Get-ChildItem C:\kit
if ((Get-Content C:\kit\result.txt | Select-Object -Last 1) -ne 'ALL WELL') { exit 1 }
