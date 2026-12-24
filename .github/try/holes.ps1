# Temporary: what a mod does of its own accord, in a sandbox and without one.
$ErrorActionPreference = 'Continue'
. "$PSScriptRoot\native.ps1"
Get-Content "$PSScriptRoot\common.ps1" -Raw | Invoke-Expression
$jdk = (Get-ChildItem env:JAVA_HOME_21* | Select-Object -First 1).Value
$lib = 'C:\try\lib'
mkdir $lib, C:\try\own, C:\t\shots -Force | Out-Null
Copy-Item -Recurse $jdk C:\try\jdk
$java = 'C:\try\jdk\bin\java.exe'
foreach ($one in 'lwjgl', 'lwjgl-glfw', 'lwjgl-tinyfd') { foreach ($kind in '', '-natives-windows') {
  Invoke-WebRequest "https://repo1.maven.org/maven2/org/lwjgl/$one/3.3.3/$one-3.3.3$kind.jar" -OutFile "$lib\$one$kind.jar"
} }
Invoke-WebRequest https://libraries.minecraft.net/com/mojang/text2speech/1.17.9/text2speech-1.17.9.jar -OutFile "$lib\text2speech.jar"
Invoke-WebRequest https://repo1.maven.org/maven2/net/java/dev/jna/jna/5.14.0/jna-5.14.0.jar -OutFile "$lib\jna.jar"
Invoke-WebRequest https://repo1.maven.org/maven2/net/java/dev/jna/jna-platform/5.14.0/jna-platform-5.14.0.jar -OutFile "$lib\jna-platform.jar"
Invoke-WebRequest https://repo1.maven.org/maven2/org/slf4j/slf4j-api/2.0.9/slf4j-api-2.0.9.jar -OutFile "$lib\slf4j.jar"
& C:\try\jdk\bin\javac.exe -nowarn -cp "$lib\*" -d $lib "$PSScriptRoot\Holes.java"
$cp = "$lib;" + ((Get-ChildItem $lib -Filter *.jar).FullName -join ';')
$exe = 'C:\try\voice_try.exe'
Copy-Item (Get-ChildItem target\debug -Recurse -Filter voice_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName $exe
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Set-Content C:\try\pick.txt 'to pick'
# Somebody whose Discord is running, as far as its pipe goes: open to that person and nobody else.
$discord = Start-Job { while ($true) { $p = New-Object IO.Pipes.NamedPipeServerStream 'discord-ipc-0', 'InOut', 4; $p.WaitForConnection(); $b = New-Object byte[] 8; $n = $p.Read($b, 0, 8); "discord heard $n"; $p.Dispose() } }
foreach ($how in 'free', 'boxed') {
  "==== $how"
  $own = "C:\try\own-$how"; mkdir $own -Force | Out-Null
  powershell -STA -Command "Set-Clipboard 'from outside'"
  Set-Content C:\try\lib\args.txt "-cp `"$($cp -replace '\\', '/')`" -Dpick=C:/try/pick.txt -XX:+UnlockDiagnosticVMOptions -XX:+BytecodeVerificationLocal Holes"
  $log = "C:\try\$how.txt"
  $p = Start-Process $exe -ArgumentList $how, '-', $java, $lib, $own, '@C:\try\lib\args.txt' -PassThru -NoNewWindow -RedirectStandardOutput $log -RedirectStandardError "$log.err"
  $seen = @{}
  $from = Get-Date
  while (-not $p.HasExited -and ((Get-Date) - $from).TotalSeconds -lt 420) {
    Start-Sleep -Milliseconds 700
    $text = Get-Content $log -Raw -ErrorAction SilentlyContinue
    foreach ($word in 'LISTENING', 'COPIED', 'SPEAKING', 'GLFW WAITS', 'DIALOG') {
      $times = ([regex]::Matches("$text", $word)).Count
      if ($times -le [int]$seen[$word]) { continue }
      $seen[$word] = $times
      switch ($word) {
        'LISTENING' {
          Start-Sleep 2
          foreach ($url in 'http://localhost:25598/own', 'http://localhost:25597/all', 'http://127.0.0.1:25597/all4') { "outside, curl $url`: " + (curl.exe -s -m 8 $url) }
          $edge = Get-ChildItem 'C:\Program Files*\Microsoft\Edge\Application\msedge.exe' | Select-Object -First 1
          $e = Start-Process $edge.FullName -ArgumentList '--headless=new', '--disable-gpu', '--no-first-run', '--user-data-dir=C:\try\edge', '--dump-dom', 'http://localhost:25598/edge' -PassThru -RedirectStandardOutput C:\try\edge.txt -RedirectStandardError C:\try\edge.err
          $e.WaitForExit(20000) | Out-Null; "outside, a browser: " + (Get-Content C:\try\edge.txt -Raw)
        }
        'COPIED' { "outside, an image was copied: " + (powershell -STA -Command "Add-Type -AssemblyName System.Windows.Forms; [Windows.Forms.Clipboard]::ContainsImage()") }
        'GLFW WAITS' { "outside, clipboard: " + (powershell -STA -Command "Get-Clipboard") }
        'DIALOG' { Start-Sleep 3; Shot "$how-dialog-$times"; Get-Process | Where-Object MainWindowTitle | ForEach-Object { "    window: $($_.Name) $($_.MainWindowTitle)" }; [Windows.Forms.SendKeys]::SendWait('{ENTER}') }
      }
    }
  }
  if (-not $p.HasExited) { "still running, stopped"; Shot "$how-stuck"; Stop-Process -Id $p.Id -Force }
  Get-Content $log, "$log.err" | Select-String -NotMatch 'Sharing is only'
  "discord: $(Receive-Job $discord)"
  Get-Process explorer, rundll32, cmd -ErrorAction SilentlyContinue | ForEach-Object { "    runs: $($_.Name) $($_.MainWindowTitle)" }
}
Stop-Job $discord
"==== the narrator, step by step"
Set-Content C:\try\lib\speak.ps1 @'
function Try-It($what, $how) { try { "$what`: $(& $how)" } catch { "$what`: FAILS $($_.Exception.Message) $($_.Exception.HResult)" } }
$v = $null
Try-It 'voice' { $script:v = New-Object -ComObject SAPI.SpVoice; $v -ne $null }
Try-It 'voices' { $v.GetVoices().Count }
Try-It 'its voice' { $v.Voice.Id }
Try-It 'speaks' { $v.Speak('hello there') }
Try-It 'with a voice given' { $c = New-Object -ComObject SAPI.SpObjectTokenCategory; $c.SetId('HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Speech\Voices', $false); $t = $c.EnumerateTokens(); $v.Voice = $t.Item(0); "$($t.Count) $($v.Voice.Id) $($v.Speak('hello again'))" }
Try-It 'outputs' { $v.GetAudioOutputs().Count }
Try-It 'into memory' { $m = New-Object -ComObject SAPI.SpMemoryStream; $v.AudioOutputStream = $m; $r = $v.Speak('hello memory'); "$r $($m.GetData().Length)" }
Try-It 'straight to the loudspeaker' { $v = New-Object -ComObject SAPI.SpVoice; $o = New-Object -ComObject SAPI.SpMMAudioOut; $v.AudioOutputStream = $o; "$($v.Speak('hello there loudspeaker')) $($v.Status.RunningState)" }
Try-It 'the same, not waiting' { $v = New-Object -ComObject SAPI.SpVoice; $v.AudioOutputStream = New-Object -ComObject SAPI.SpMMAudioOut; $r = $v.Speak('hello there again', 1); "$r $($v.WaitUntilDone(8000))" }
Try-It 'the registry' { (Get-ChildItem HKLM:\SOFTWARE\Microsoft\Speech\Voices\Tokens).Name -join ' ' }
Try-It 'own registry' { (Get-ChildItem HKCU:\Software\Microsoft\Speech -ErrorAction Stop).Name -join ' ' }
Try-It 'make there' { New-Item HKCU:\Software\Microsoft\Speech\Try -Force -ErrorAction Stop | Out-Null; 'made' }
'@
Set-Content C:\try\Speak.java 'public class Speak { public static void main(String[] a) throws Exception { new ProcessBuilder("powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", "Get-Content C:/try/lib/speak.ps1 -Raw | iex").inheritIO().start().waitFor(); } }'
& C:\try\jdk\bin\javac.exe -d C:\try\lib C:\try\Speak.java
foreach ($how in 'free', 'boxed') { "-- $how"; & $exe $how - $java C:\try\lib "C:\try\own-$how" -cp C:/try/lib Speak 2>&1 | Select-String -NotMatch 'Sharing is only' }
"==== copying, by itself"
Set-Content C:\try\lib\clip.ps1 @'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type 'using System; using System.Runtime.InteropServices; public class C { [DllImport("user32.dll", SetLastError=true)] public static extern bool OpenClipboard(IntPtr w); [DllImport("user32.dll")] public static extern bool CloseClipboard(); [DllImport("user32.dll")] public static extern uint EnumClipboardFormats(uint f); [DllImport("user32.dll", SetLastError=true)] public static extern IntPtr GetClipboardData(uint f); [DllImport("user32.dll")] public static extern int GetClipboardFormatName(uint f, System.Text.StringBuilder b, int n); [DllImport("kernel32.dll")] public static extern UIntPtr GlobalSize(IntPtr h); }'
"watching"; $before = ''
foreach ($i in 1..60) {
  $now = "not opened $([Runtime.InteropServices.Marshal]::GetLastWin32Error())"
  if ([C]::OpenClipboard([IntPtr]::Zero)) {
    $now = ''; $f = 0
    while (($f = [C]::EnumClipboardFormats($f)) -ne 0) { $n = New-Object Text.StringBuilder 100; [void][C]::GetClipboardFormatName($f, $n, 100); $h = [C]::GetClipboardData($f); $now += " $f$n=$(if ($h -eq 0) { 'none' } elseif ($f -eq 2) { 'bitmap' } else { [C]::GlobalSize($h) })" }
    [void][C]::CloseClipboard()
  }
  if ($now -ne $before) { "$(Get-Date -Format HH:mm:ss) outside sees: $now"; $before = $now }
  Start-Sleep -Milliseconds 700
}
'@
foreach ($how in 'free', 'boxed') {
  "-- $how"; $log = "C:\try\front-$how.txt"; $seen = "C:\try\seen-$how.txt"
  $w = Start-Process powershell -ArgumentList '-STA', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', 'C:\try\lib\clip.ps1' -PassThru -NoNewWindow -RedirectStandardOutput $seen
  foreach ($i in 1..30) { if ((Get-Content $seen -Raw) -match 'watching') { break }; Start-Sleep 1 }
  $p = Start-Process $exe -ArgumentList $how, '-', $java, $lib, "C:\try\own-$how", '@C:\try\lib\args.txt', 'front' -PassThru -NoNewWindow -RedirectStandardOutput $log
  $null = $p.WaitForExit(60000); if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }; $null = $w.WaitForExit(30000)
  Get-Content $log | Select-String 'awt|front|copy|SPEECH'; Get-Content $seen
}
"==== the narrator, how loud"
foreach ($how in 'free', 'boxed') {
  "-- $how"; $log = "C:\try\loud-$how.txt"
  $p = Start-Process $exe -ArgumentList $how, '-', $java, $lib, "C:\try\own-$how", '@C:\try\lib\args.txt', 'narrator' -PassThru -NoNewWindow -RedirectStandardOutput $log -RedirectStandardError "$log.err"
  powershell -NoProfile -ExecutionPolicy Bypass -File "$PSScriptRoot\scripts\heard.ps1" -Seconds 14
  if (-not $p.HasExited) { $null = $p.WaitForExit(20000); if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force } }
  Get-Content $log, "$log.err" | Select-String -NotMatch 'Sharing is only'
}
"==== how much room, by each Java"
Set-Content C:\try\Room.java 'public class Room { public static void main(String[] a) throws Exception { java.io.File f = new java.io.File("."); System.out.println(System.getProperty("java.version") + " total " + (f.getTotalSpace() >> 30) + " free " + (f.getFreeSpace() >> 30) + " usable " + (f.getUsableSpace() >> 30) + " of nothing " + new java.io.File("no such").getUsableSpace() + " appdata " + System.getenv("APPDATA")); } }'
& C:\try\jdk\bin\javac.exe --release 8 -d C:\try\lib C:\try\Room.java 2>$null
foreach ($which in '8', '11', '17', '21', '25') {
  $from = (Get-ChildItem "env:JAVA_HOME_$($which)_*" -ErrorAction SilentlyContinue | Select-Object -First 1).Value
  if (-not $from) { "no Java $which here"; continue }
  Copy-Item -Recurse $from "C:\try\jdk$which"
  foreach ($how in 'free', 'boxed') { "$how`: " + ((& $exe $how - "C:\try\jdk$which\bin\java.exe" C:\try\lib "C:\try\own-$how" '-XX:+UnlockDiagnosticVMOptions' '-XX:+BytecodeVerificationLocal' -cp C:/try/lib Room 2>&1 | Select-String -NotMatch 'Sharing is only') -join ' | ') }
}
exit 0
