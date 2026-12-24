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
exe=$(find target/debug -type f -perm +111 -name 'voice_try-*' | grep -v '\.' | head -1); echo "exe $exe"
codesign -d --entitlements - --xml "$jdk/bin/java" 2>/dev/null | plutil -p - ; codesign -dv "$jdk/bin/java" 2>&1 | grep -i "flags\|Authority\|Identifier"
system_profiler SPAudioDataType
for db in "/Library/Application Support/com.apple.TCC/TCC.db" "$HOME/Library/Application Support/com.apple.TCC/TCC.db"; do
  echo "== $db"; sudo sqlite3 "$db" "select service,client,client_type,auth_value from access where service like '%icrophone%'"
done
"$jdk/bin/java" -cp "$cp" Try tone > /tmp/try/tone.txt 2>&1 &
tone=$!
sleep 4; cat /tmp/try/tone.txt
try() { # how rules what...
  local how=$1 rules=$2; shift 2
  echo "---- $how rules $rules"
  GEODE_TRY_RULES="$rules" "$exe" $how - "$jdk/bin/java" $lib /tmp/try/own -XstartOnFirstThread -cp "$cp" Try "$@" 2>&1 | grep -v "Sharing is only\|^\s*at " &
  local pid=$!; ( sleep 60; kill $pid 2>/dev/null ) & wait $pid
}
from=$(date '+%Y-%m-%d %H:%M:%S')
try free "" javax openal
try boxed "" javax openal
try boxed "(allow device-microphone)" javax openal
try boxed "(allow device-microphone)(allow mach-lookup (global-name \"com.apple.tccd\") (global-name \"com.apple.tccd.system\"))" javax openal
try free "" glfw sdl
try boxed "" glfw sdl
kill $tone
echo "==== refused by the sandbox"
log show --start "$from" --style compact --predicate 'sender == "Sandbox"' | grep 'java(' | sed 's/.*Sandbox: //' | sort | uniq -c | sort -rn | head -60
echo "==== asked of the one who decides"
log show --start "$from" --style compact --info --predicate 'process == "tccd" and (eventMessage contains "icrophone" or eventMessage contains "AUTHREQ")' | cut -c1-400 | head -60
exit 0
