# Minecraft in Geode's sandbox on a real Windows PC. No administrator, no driver, nothing installed.
param([string]$What = 'test')
$ErrorActionPreference = 'Continue'; $ProgressPreference = 'SilentlyContinue'
# From a newer PowerShell this one is told of modules that it cannot load.
$env:PSModulePath = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\Modules;$env:ProgramFiles\WindowsPowerShell\Modules"
$here = $PSScriptRoot; $work = "$here\work"; $port = if ($env:GEODE_TEST_SERVER_PORT) { $env:GEODE_TEST_SERVER_PORT } else { '25590' }
$file = if ($What -eq 'play') { "$here\play.txt" } else { "$here\result.txt" }
$script:all = New-Object Collections.Generic.List[string]
function Say([string]$line) { $script:all.Add($line); [IO.File]::AppendAllText($file, "$line`r`n"); Write-Host $line }
[IO.File]::WriteAllText($file, '')
$began = Get-Date
Say "$What on $((Get-CimInstance Win32_OperatingSystem).Caption) $([Environment]::OSVersion.Version), $((Get-CimInstance Win32_Processor | Select-Object -First 1).Name), $([int]((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)) GB"
Get-CimInstance Win32_VideoController | ForEach-Object { Say "graphics: $($_.Name) $($_.DriverVersion)" }
Say "session $((Get-Process -Id $PID).SessionId), a screen of $((Get-CimInstance Win32_VideoController | Select-Object -First 1).CurrentHorizontalResolution) wide"
if ((Get-Process LogonUI -ErrorAction SilentlyContinue)) { Say 'NOT READY: this PC is locked or nobody is signed in. Nothing can open a game now.'; exit 1 }
# So that it does not go to sleep in the middle.
Add-Type -Name Awake -Namespace Kit -MemberDefinition '[DllImport("kernel32")] public static extern uint SetThreadExecutionState(uint f);'
[void][Kit.Awake]::SetThreadExecutionState([uint32]'0x80000003')
if (Test-Path $work) { cmd /c rd /s /q "$work" }
New-Item -ItemType Directory -Force "$work\geode\java", "$work\out" | Out-Null
Copy-Item -Recurse "$here\scripts" "$work\scripts"
Get-ChildItem "$work\scripts\*.txt" | ForEach-Object { [IO.File]::WriteAllText($_.FullName, [IO.File]::ReadAllText($_.FullName).Replace('25590', $port)) }
$env:GEODE_HOME = "$work\geode"; $env:GEODE_TRY_WINDOW = "$here\geode-window.exe"; $env:GEODE_TRY_DRAG = "$work\scripts\drag.jar"

# Geode gets Java from Adoptium's service. While that is down, the same files from the same people, off GitHub.
[Net.ServicePointManager]::SecurityProtocol = 'Tls12'
$up = try { (Invoke-WebRequest -UseBasicParsing -UserAgent geode-test 'https://api.adoptium.net/v3/assets/latest/21/hotspot?architecture=x64&image_type=jre&os=windows').StatusCode -eq 200 } catch { $false }
Say "Adoptium answers: $up"
if (-not $up) {
  foreach ($v in 8, 21, 25) {
    try {
      $asset = (Invoke-RestMethod -UserAgent geode-test "https://api.github.com/repos/adoptium/temurin$v-binaries/releases/latest").assets | Where-Object name -match '^OpenJDK\d+U-jre_x64_windows_hotspot_.*\.zip$' | Select-Object -First 1
      Invoke-WebRequest -UseBasicParsing $asset.browser_download_url -OutFile "$work\java.zip"
      $right = ([Text.Encoding]::ASCII.GetString((Invoke-WebRequest -UseBasicParsing "$($asset.browser_download_url).sha256.txt").Content) -split '\s')[0]
      if ((Get-FileHash "$work\java.zip").Hash -ne $right) { throw 'it is not what they say it is' }
      Expand-Archive "$work\java.zip" "$work\geode\java\temurin-$v"; [IO.File]::WriteAllText("$work\geode\java\temurin-$v\.geode-unpacked", '')
      Say "Java $v from GitHub: $($asset.name)"
    } catch { Say "Java $v could not be had from GitHub either: $_" }
  }
  Remove-Item "$work\java.zip" -ErrorAction SilentlyContinue
}

function Tone($path) {
  $rate = 48000; $n = $rate * 4; $wav = New-Object IO.MemoryStream; $w = New-Object IO.BinaryWriter $wav
  $w.Write([Text.Encoding]::ASCII.GetBytes('RIFF')); $w.Write([int](36 + $n * 2)); $w.Write([Text.Encoding]::ASCII.GetBytes('WAVEfmt ')); $w.Write(16); $w.Write([int16]1); $w.Write([int16]1); $w.Write($rate); $w.Write($rate * 2); $w.Write([int16]2); $w.Write([int16]16); $w.Write([Text.Encoding]::ASCII.GetBytes('data')); $w.Write([int]($n * 2))
  for ($i = 0; $i -lt $n; $i++) { $w.Write([int16](12000 * [Math]::Sin($i * 2 * [Math]::PI * 880 / $rate))) }
  [IO.File]::WriteAllBytes($path, $wav.ToArray())
}
Tone "$work\scripts\tone.wav"

# What a player would notice, for the top of the file.
$short = New-Object Collections.Generic.List[string]
function Play([string]$script, [string]$called) {
  Say ''; Say "######## $called, $([int]((Get-Date) - $began).TotalMinutes) minutes in"
  $over = $false
  & "$here\geode-test.exe" "$work\scripts\$script.txt" "$work\out\$script" 2>&1 | ForEach-Object {
    $line = "$_"; Say "$line$(if ($line -like '*THE SERVER IS UP*') { ": $(Get-Date -Format HH:mm:ss)" })"
    if ($line -match '^\[.*\] over$') { $over = $true }
    if ($line -match '^(PASS|FAIL) (\w+): (.*)$') { $short.Add("$($matches[1])  ${called}: $($matches[3])$(if ($matches[2] -eq 'F') { '  (without the sandbox, to compare)' })") }
    if ($line -match 'frames: drawn by (.*)$') { $short.Add("      ${called}: drawn by $($matches[1])") }
  }
  if (-not $over) { $short.Add("FAIL  ${called}: the test did not get to its end") }
}
if ($What -eq 'play') { Play 'play' 'by hand' } elseif ($env:GEODE_TEST_ONLY) { Play $env:GEODE_TEST_ONLY 'only this' } else {
  # In these nobody is asked whether other computers may join.
  Play 'voice' '1.21.1 with voice chat and Controlify'; Play 'newest' 'the newest, 26.4.1'; Play 'old' '1.12.2 with Forge'; Play 'speed' 'how fast'; Play 'files' 'files, controllers and a server'
  # Last, because Windows may have a question about these two, and it stays in front.
  Say ''; Say '######## the sandbox itself'
  $env:GEODE_TEST_SERVER_PORT = $port
  & "$here\sandbox-test.exe" 2>&1 | ForEach-Object { Say "$_" }
  $short.Add("$(if ($LASTEXITCODE -eq 0) { 'PASS' } else { 'FAIL' })  the sandbox itself: a program in it finds no way out")
  Play 'lan' 'a server for another computer'
  $came = @($script:all | Where-Object { $_ -match '\]: (\w+) joined the game' } | ForEach-Object { $matches[1] } | Where-Object { $_ -notlike 'Tester*' } | Select-Object -Unique)
  $short.Add("      the server for another computer, port ${port}: up until $(Get-Date -Format HH:mm), joined by $(if ($came) { $came -join ', ' } else { 'nobody' })")
  # Nobody answers it, this least of all.
  $asked = @(Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -match 'FirewallControlPanel|ShowNotificationDialog|FirewallUX' }).Count
  $short.Add("      a question from Windows' firewall: $(if ($asked) { 'is there, and nobody answered it' } else { 'none that this could see' })")
}

Say ''; Say '######## what is left behind'
Start-Sleep 3
Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -like "$work*" } | ForEach-Object { Say "still running, and stopped now: $($_.Name)"; Stop-Process -Id $_.ProcessId -Force }
if ($env:GEODE_TEST_KEEP -ne '1') { cmd /c rd /s /q "$work" 2>&1 | Out-Null }
Say "the folder with the downloads: $(if (Test-Path $work) { 'still there' } else { 'gone' })"
Say "sandboxes left: $(@(Get-ChildItem "$env:LOCALAPPDATA\Packages" -Filter 'geode.*' -ErrorAction SilentlyContinue).Count)"
$key = Get-Item HKCU:\Software\Geode\Sandboxes -ErrorAction SilentlyContinue
Say "names left in the registry: $(if ($key) { @($key.GetValueNames()).Count + @($key.GetSubKeyNames()).Count } else { 0 })"
$rules = @(Get-NetFirewallApplicationFilter -ErrorAction SilentlyContinue | Where-Object Program -like "$here*")
Say "rules that Windows made for programs that were in it: $($rules.Count)"
foreach ($rule in $rules) { $what = $rule | Get-NetFirewallRule; Say "  $($what.DisplayName), $($what.Direction), $($what.Action), $($rule.Program)" }
[void][Kit.Awake]::SetThreadExecutionState([uint32]'0x80000000')

$bad = @($short | Where-Object { $_ -like 'FAIL*' }).Count
if ($What -ne 'play') {
  $top = @("$(if ($bad) { "$bad THINGS TO LOOK AT" } else { 'ALL WELL' }), after $([int]((Get-Date) - $began).TotalMinutes) minutes") + $short + '', '######## and all of it', ''
  [IO.File]::WriteAllLines($file, [string[]]($top + $script:all))
  $top | ForEach-Object { Write-Host $_ }
}
exit $(if ($bad) { 1 } else { 0 })
