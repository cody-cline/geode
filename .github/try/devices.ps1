# Temporary: a sound card and two controllers that are not there, and who sees them.
$ErrorActionPreference = 'Continue'
$java = "$env:JAVA_HOME_21_X64\bin\java.exe"
$lib = 'C:\try\lib'
mkdir $lib, C:\try\own, C:\vigem | Out-Null
foreach ($one in 'lwjgl', 'lwjgl-openal', 'lwjgl-glfw', 'lwjgl-sdl') {
  foreach ($kind in '', '-natives-windows') {
    Invoke-WebRequest "https://repo1.maven.org/maven2/org/lwjgl/$one/3.4.3/$one-3.4.3$kind.jar" -OutFile "$lib\$one$kind.jar"
  }
}
& "$env:JAVA_HOME_21_X64\bin\javac.exe" -cp "$lib\*" -d $lib ..\.github\try\Try.java
$cp = "$lib;" + ((Get-ChildItem $lib -Filter *.jar).FullName -join ';')
$exe = (Get-ChildItem target\debug -Recurse -Filter voice_try-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1).FullName
function Try-It($how, $caps, $what) {
  "---- $how caps $caps"
  & $exe $how $caps $java $lib C:\try\own '-cp' $cp Try @what 2>&1 | ForEach-Object { "$_" }
}

# The controllers.
gh release download v1.22.0 --repo nefarius/ViGEmBus --pattern ViGEmBus_1.22.0_x64_x86_arm64.exe --dir C:\vigem
if ((Get-FileHash C:\vigem\ViGEmBus_1.22.0_x64_x86_arm64.exe).Hash -ne '89220A7865076B342892F98865F3499FB7C4CFD673159E89D352C360FD014C6A') { throw 'not that driver' }
$p = Start-Process C:\vigem\ViGEmBus_1.22.0_x64_x86_arm64.exe -ArgumentList '/exenoui /qn /norestart' -PassThru -Wait
"driver: $($p.ExitCode)"
Invoke-WebRequest https://api.nuget.org/v3-flatcontainer/nefarius.vigem.client/1.21.256/nefarius.vigem.client.1.21.256.nupkg -OutFile C:\vigem\client.zip
if ((Get-FileHash C:\vigem\client.zip).Hash -ne 'FF460031B33E0882CD1166FE2D072D0FE97578480C61ED85DCCFA6C930FDB55E') { throw 'not that client' }
Expand-Archive C:\vigem\client.zip C:\vigem\client
$pads = Start-Process pwsh -ArgumentList '-File', "$PSScriptRoot\pads.ps1" -PassThru -NoNewWindow -RedirectStandardOutput C:\vigem\pads.txt -RedirectStandardError C:\vigem\pads.err
Start-Sleep 25
Get-Content C:\vigem\pads.txt, C:\vigem\pads.err
Get-PnpDevice -PresentOnly | Where-Object { $_.FriendlyName -match 'ViGEm|Xbox|Wireless|game|HID' -or $_.InstanceId -match 'VID_045E|VID_054C' } | Format-Table Status, Class, FriendlyName, InstanceId -AutoSize | Out-String -Width 200

# The tone.
$tone = Start-Process $java -ArgumentList '-cp', $cp, 'Try', 'tone' -PassThru -NoNewWindow -RedirectStandardOutput C:\try\tone.txt -RedirectStandardError C:\try\tone.err
Start-Sleep 3
Get-Content C:\try\tone.txt, C:\try\tone.err
Get-ItemProperty HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone, HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone | Select-Object Value, PSPath | Format-List

$device = 'S-1-15-3-787448254-1207972858-3558633622-1059886964'
$named = 'S-1-15-3-1024-3996699186-3595629362-3480063212-3905085333-2276303035-3068169911-3004821721-4252886170'
$hear = @('openal', 'javax')
Try-It free - $hear
Try-It boxed - $hear
Try-It boxed $device $hear
Try-It boxed $named $hear
Try-It boxed "$device,$named" $hear
Get-ChildItem -Recurse HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone -ErrorAction SilentlyContinue | Format-List Name, Property

$see = @('glfw', 'sdl')
Try-It free - $see
Try-It boxed - $see
Try-It boxed 'S-1-15-3-1293833650-298840431-285264776-805306385,S-1-15-3-1024-1046399399-2930200366-2987218432-2534044392-2246125859-3426736648-2380978411-3024971649' $see
Stop-Process -Id $pads.Id, $tone.Id -Force
exit 0
