# Temporary: the real game, by the scripts named, with a sound card and a controller that are not there.
param([string]$Scripts, [string]$Pads = '')
$quiet = $Scripts -match 'play'
$ErrorActionPreference = 'Continue'
mkdir C:\mesa, C:\mesa7z, C:\shots, C:\out, C:\try -Force | Out-Null
gh release download 26.3.2 --repo pal1000/mesa-dist-win --pattern mesa3d-26.3.2-release-msvc.7z --dir C:\mesa7z
if ((Get-FileHash C:\mesa7z\mesa3d-26.3.2-release-msvc.7z).Hash -ne 'C84F03AB5732298821E9D72C9D459F5301A1F1A98CE9A195F0E5FABFC8056D08') { throw 'not that Mesa' }
7z x -y C:\mesa7z\mesa3d-26.3.2-release-msvc.7z -oC:\mesa7z\out | Out-Null
foreach ($one in 'opengl32.dll', 'libgallium_wgl.dll', 'dxil.dll') { Copy-Item "C:\mesa7z\out\x64\$one" C:\mesa -ErrorAction Continue }
$env:GEODE_TEST_MESA = 'C:\mesa'; $env:GALLIUM_DRIVER = 'llvmpipe'; $env:GEODE_HOME = 'C:\try\geode'
if ($Scripts -match 'obs') {
  # As a graphics card's own driver is found, because OBS looks for Windows' own OpenGL.
  Copy-Item C:\mesa\libgallium_wgl.dll C:\Windows\System32\mesadrv.dll; Copy-Item C:\mesa\dxil.dll C:\Windows\System32 -ErrorAction SilentlyContinue
  $at = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\OpenGLDrivers\MSOGL'; New-Item $at -Force | Out-Null
  Set-ItemProperty $at DLL mesadrv.dll; foreach ($n in @{ DriverVersion = 1; Flags = 1; Version = 2 }.GetEnumerator()) { Set-ItemProperty $at $n.Key $n.Value -Type DWord }
  $env:GEODE_TEST_MESA = $null; Get-ItemProperty $at | Out-String
}
# Adoptium answers nobody today, and this machine has its Javas already.
foreach ($v in 8, 17, 21, 25) {
  $from = [Environment]::GetEnvironmentVariable("JAVA_HOME_${v}_X64"); $to = "$env:GEODE_HOME\java\temurin-$v"
  if ($from -and -not (Test-Path $to)) { mkdir "$env:GEODE_HOME\java" -Force | Out-Null; Copy-Item -Recurse $from $to; '' | Set-Content "$to\.geode-unpacked"; "own Java $v" }
}
# A tone, over and over, out of the loudspeaker that is the microphone's other end.
$rate = 48000; $n = $rate * 2; $wav = [IO.MemoryStream]::new(); $w = [IO.BinaryWriter]::new($wav)
$w.Write([Text.Encoding]::ASCII.GetBytes('RIFF')); $w.Write([int](36 + $n * 2)); $w.Write([Text.Encoding]::ASCII.GetBytes('WAVEfmt ')); $w.Write(16); $w.Write([int16]1); $w.Write([int16]1); $w.Write($rate); $w.Write($rate * 2); $w.Write([int16]2); $w.Write([int16]16); $w.Write([Text.Encoding]::ASCII.GetBytes('data')); $w.Write([int]($n * 2))
for ($i = 0; $i -lt $n; $i++) { $w.Write([int16](12000 * [Math]::Sin($i * 2 * [Math]::PI * 440 / $rate))) }
[IO.File]::WriteAllBytes('C:\try\tone.wav', $wav.ToArray())
$tone = if (-not $quiet) { Start-Process pwsh -ArgumentList '-Command', "`$p = [System.Media.SoundPlayer]::new('C:\try\tone.wav'); `$p.PlaySync(); while (`$true) { `$p.PlaySync() }" -PassThru -WindowStyle Hidden }
if ($Pads) {
  mkdir C:\vigem -Force | Out-Null
  gh release download v1.22.0 --repo nefarius/ViGEmBus --pattern ViGEmBus_1.22.0_x64_x86_arm64.exe --dir C:\vigem
  if ((Get-FileHash C:\vigem\ViGEmBus_1.22.0_x64_x86_arm64.exe).Hash -ne '89220A7865076B342892F98865F3499FB7C4CFD673159E89D352C360FD014C6A') { throw 'not that driver' }
  "driver: $((Start-Process C:\vigem\ViGEmBus_1.22.0_x64_x86_arm64.exe -ArgumentList '/exenoui /qn /norestart /l*v C:\vigem\msi.txt' -PassThru -Wait).ExitCode)"
  $log = Get-Content C:\vigem\msi.txt; $at = ($log | Select-String 'Return value 3' | Select-Object -First 1).LineNumber
  if ($at) { $log[([Math]::Max(0, $at - 40))..($at + 2)]; Get-Content C:\Windows\INF\setupapi.dev.log -Tail 80 }
  Invoke-WebRequest https://api.nuget.org/v3-flatcontainer/nefarius.vigem.client/1.21.256/nefarius.vigem.client.1.21.256.nupkg -OutFile C:\vigem\client.zip
  if ((Get-FileHash C:\vigem\client.zip).Hash -ne 'FF460031B33E0882CD1166FE2D072D0FE97578480C61ED85DCCFA6C930FDB55E') { throw 'not that client' }
  Expand-Archive C:\vigem\client.zip C:\vigem\client -Force
  $pad = Start-Process pwsh -ArgumentList '-ExecutionPolicy', 'Bypass', '-File', "$PSScriptRoot\pads.ps1", '-Only', $Pads, '-Walk' -PassThru -NoNewWindow -RedirectStandardOutput C:\vigem\pads.txt -RedirectStandardError C:\vigem\pads.err
  Start-Sleep 30
  Get-Content C:\vigem\pads.txt, C:\vigem\pads.err
}
$shots = Start-Job {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  while ($true) {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    $g = [System.Drawing.Graphics]::FromImage($i)
    try { $g.CopyFromScreen(0, 0, 0, 0, $i.Size); $i.Save("C:\shots\$(Get-Date -Format HHmmss).png") } catch { "$_" }
    Start-Sleep 5
  }
}
Copy-Item -Recurse "$PSScriptRoot\scripts" C:\try\scripts -Force
$exe = (Get-ChildItem target\debug -Recurse -Filter game_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName
foreach ($one in $Scripts -split ' ') {
  "######## $one $(Get-Date -Format HH:mm:ss)"
  & $exe "C:\try\scripts\$one.txt" "C:\out\$one" 2>&1 | ForEach-Object { "$_" }
}
Stop-Job $shots
if ($tone) { Stop-Process -Id $tone.Id -Force -ErrorAction SilentlyContinue }
if ($Pads) { Stop-Process -Id $pad.Id -Force -ErrorAction SilentlyContinue; Get-Content C:\vigem\pads.err }
exit 0
