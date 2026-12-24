#!/bin/bash
# Temporary: a sound card that is not there, and who hears it on a Mac.
sw_vers; csrutil status; id
arch=$([ "$(uname -m)" = arm64 ] && echo -arm64)
jdk=$([ -n "$arch" ] && echo "$JAVA_HOME_21_arm64" || echo "$JAVA_HOME_21_X64")
lib=/tmp/try/lib; mkdir -p $lib /tmp/try/own
for one in lwjgl lwjgl-openal lwjgl-glfw lwjgl-sdl; do for kind in "" "-natives-macos$arch"; do
  curl -sfL -o "$lib/$one$kind.jar" "https://repo1.maven.org/maven2/org/lwjgl/$one/3.4.3/$one-3.4.3$kind.jar"
done; done
"$jdk/bin/javac" -cp "$lib/*" -d $lib ../.github/try/Try.java
cp="$lib:$(ls $lib/*.jar | tr '\n' ':')"
exe=$(ls -t $(find target/debug -type f -perm +111 -name 'voice_try-*' | grep -v '\.') | head -1); echo "exe $exe"
codesign -d --entitlements - --xml "$jdk/bin/java" 2>/dev/null | plutil -p - ; codesign -dv "$jdk/bin/java" 2>&1 | grep -i "flags\|Authority\|Identifier"
system_profiler SPAudioDataType
for db in "/Library/Application Support/com.apple.TCC/TCC.db" "$HOME/Library/Application Support/com.apple.TCC/TCC.db"; do
  echo "== $db"; sudo sqlite3 "$db" "select service,client,client_type,auth_value from access where service like '%icrophone%'"
done
"$jdk/bin/java" -Dplay="Background Music" -cp "$cp" Try tone > /tmp/try/tone.txt 2>&1 &
tone=$!
sleep 4; cat /tmp/try/tone.txt
try() { # how rules what...
  local how=$1 rules=$2; shift 2
  echo "---- $how rules $rules"
  GEODE_TRY_RULES="$rules" "$exe" $how - "$jdk/bin/java" $lib /tmp/try/own -XstartOnFirstThread -Dhear="Background Music" -cp "$cp" Try "$@" 2>&1 | grep -v "Sharing is only\|^\s*at \|mixer" &
  local pid=$!; ( sleep 60; kill $pid 2>/dev/null ) & wait $pid
}
mic="(allow device-microphone)"
ask='(allow mach-lookup (global-name "com.apple.tccd") (global-name "com.apple.tccd.system"))'
try free "" av javax openal
try boxed "$mic" av javax openal av
try boxed "$mic$ask" av javax openal av
try boxed "$mic"'(allow mach-lookup (global-name "com.apple.tccd"))' av
try boxed "$mic"'(allow mach-lookup (global-name "com.apple.tccd.system"))' av
try boxed "" av javax openal

# As macOS sees it when Geode started the game: the one that is asked about is
# the app, by what its bundle says.
bundle() { # name plist-extra entitlements
  local app="/tmp/try/$1.app"; rm -rf "$app"; mkdir -p "$app/Contents/MacOS"
  cp "$exe" "$app/Contents/MacOS/geode"
  cat > "$app/Contents/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>try.$1</string><key>CFBundleName</key><string>$1</string>
<key>CFBundleExecutable</key><string>geode</string><key>CFBundlePackageType</key><string>APPL</string>$2</dict></plist>
P
  if [ -n "$3" ]; then
    echo "<?xml version=\"1.0\" encoding=\"UTF-8\"?><!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\"><plist version=\"1.0\"><dict>$3</dict></plist>" > /tmp/try/ent.plist
    codesign -f -s - --options runtime --entitlements /tmp/try/ent.plist "$app" 2>&1
  else
    codesign -f -s - --options runtime "$app" 2>&1
  fi
  echo "==== the app $1"
  local from; from=$(date '+%Y-%m-%d %H:%M:%S')
  rm -f /tmp/try/$1.txt
  open -W -n --stdout /tmp/try/$1.txt --stderr /tmp/try/$1.txt --env "GEODE_TRY_RULES=$mic$ask" "$app" --args boxed - "$jdk/bin/java" $lib /tmp/try/own-$1 -XstartOnFirstThread -Dhear="Background Music" -cp "$cp" Try av javax openal av &
  local pid=$!; ( sleep 40; kill $pid 2>/dev/null ) & 
  sleep 9; screencapture -x /tmp/try/$1.png
  # As the player would: the question is a window of UserNotificationCenter's.
  osascript -e 'tell application "System Events" to tell process "UserNotificationCenter" to get {name of windows, name of buttons of window 1, value of static texts of window 1}' 2>&1
  osascript -e 'tell application "System Events" to tell process "UserNotificationCenter" to click button "Allow" of window 1' 2>&1
  sleep 1; screencapture -x /tmp/try/$1-after.png; wait $pid
  grep -v "Sharing is only\|^\s*at \|mixer" /tmp/try/$1.txt
  pkill -f "/tmp/try/own-$1" 
  log show --start "$from" --style compact --info --predicate 'process == "tccd" and eventMessage contains "icrophone"' | grep -v "REQUEST_MSG\|FORWARD\|check-by-audit" | grep "^20" | cut -c1-700 | sort -u -k 5 | head -14
}
usage='<key>NSMicrophoneUsageDescription</key><string>So that others hear you.</string>'
right='<key>com.apple.security.device.audio-input</key><true/>'
bundle both "$usage" "$right"
echo "==== and the next time it is started"
bundle_again() { open -W -n --stdout /tmp/try/again.txt --stderr /tmp/try/again.txt --env "GEODE_TRY_RULES=$1" /tmp/try/both.app --args boxed - "$jdk/bin/java" $lib /tmp/try/own-again -XstartOnFirstThread -Dhear="Background Music" -cp "$cp" Try av javax openal & local pid=$!; ( sleep 30; kill $pid 2>/dev/null ) & sleep 14; screencapture -x /tmp/try/again.png; wait $pid; grep "RESULT\|FAILED" /tmp/try/again.txt; }
echo "-- with tccd"; bundle_again "$mic$ask"
echo "-- without"; bundle_again "$mic"
kill $tone
exit 0
