# Temporary: OBS as somebody has it, with its game capture on the left and its window capture on the right.
param([string]$Name)
$obs = 'C:\obs'
if (-not (Test-Path "$obs\bin")) {
  mkdir $obs -Force | Out-Null
  gh release download 33.0.3 --repo obsproject/obs-studio --pattern OBS-Studio-33.0.3-Windows-x64.zip --dir C:\try
  if ((Get-FileHash C:\try\OBS-Studio-33.0.3-Windows-x64.zip).Hash -ne '18A68C325ADBDA6F6082D5281021A8D1E35A6432842800618E8690B71925C107') { throw 'not that OBS' }
  7z x -y C:\try\OBS-Studio-33.0.3-Windows-x64.zip "-o$obs" | Out-Null
}
$conf = "$obs\config\obs-studio"; Remove-Item -Recurse -Force $conf -ErrorAction SilentlyContinue
mkdir "$conf\basic\profiles\Try", "$conf\basic\scenes", 'C:\out\obs' -Force | Out-Null
$ini = "[General]`nFirstRun=true`nLastVersion=553648131`nEnableAutoUpdates=false`nInfoIncrement=99`n[Basic]`nProfile=Try`nProfileDir=Try`nSceneCollection=Try`nSceneCollectionFile=Try`nConfigOnNewProfile=false`n"
$ini | Set-Content "$conf\global.ini"; $ini | Set-Content "$conf\user.ini"
"[General]`nName=Try`n[Output]`nMode=Simple`n[SimpleOutput]`nFilePath=C:\\out\\obs`nRecFormat2=mkv`nRecQuality=Stream`nVBitrate=2500`nStreamEncoder=x264`nRecEncoder=x264`n[Video]`nBaseCX=1280`nBaseCY=480`nOutputCX=1280`nOutputCY=480`nFPSCommon=10`n" | Set-Content "$conf\basic\profiles\Try\basic.ini"
$item = { param($name, $id, $x) @{ name = $name; id = $id; visible = $true; pos = @{ x = $x; y = 0.0 }; bounds_type = 2; bounds = @{ x = 640.0; y = 480.0 }; scale = @{ x = 1.0; y = 1.0 }; align = 5; bounds_align = 0; rot = 0.0; crop_left = 0; crop_top = 0; crop_right = 0; crop_bottom = 0; locked = $false } }
@{ name = 'Try'; current_scene = 'Scene'; current_program_scene = 'Scene'; scene_order = @(@{ name = 'Scene' }); sources = @(
  @{ id = 'game_capture'; versioned_id = 'game_capture'; name = 'Game Capture'; enabled = $true; settings = @{ capture_mode = 'window'; window = 'x:GLFW30:java.exe'; priority = 0 } },
  @{ id = 'window_capture'; versioned_id = 'window_capture'; name = 'Window Capture'; enabled = $true; settings = @{ window = 'x:GLFW30:java.exe'; priority = 0; method = 2 } },
  @{ id = 'scene'; versioned_id = 'scene'; name = 'Scene'; enabled = $true; settings = @{ id_counter = 2; items = @((& $item 'Game Capture' 1 0.0), (& $item 'Window Capture' 2 640.0)) } }) } | ConvertTo-Json -Depth 8 | Set-Content "$conf\basic\scenes\Try.json"
$p = Start-Process "$obs\bin\64bit\obs64.exe" -ArgumentList '--portable', '--multi', '--minimize-to-tray', '--disable-updater', '--disable-shutdown-check', '--disable-missing-files-check', '--startrecording' -WorkingDirectory "$obs\bin\64bit" -PassThru
Start-Sleep 40
Stop-Process -Id $p.Id -Force; Start-Sleep 2
$log = Get-ChildItem "$conf\logs" | Sort-Object LastWriteTime | Select-Object -Last 1
Copy-Item $log.FullName "C:\out\obs\$Name.log"
Get-ChildItem C:\out\obs -Filter *.mkv | Where-Object Name -NotMatch '^(boxed|free)' | ForEach-Object { Move-Item $_.FullName "C:\out\obs\$Name.mkv" -Force; "recorded $($_.Length) bytes" }
Get-Content $log.FullName | Select-String 'game-capture|window-capture|Recording|adapter|Failed|Loading up' | ForEach-Object { "$_" }
