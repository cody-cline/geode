#!/bin/bash
# Temporary: may a game in the sandbox get anywhere by asking macOS for leave?
sw_vers; csrutil status
lib=/tmp/try/lib; mkdir -p $lib
clang -fobjc-arc -Wno-deprecated-declarations -framework AppKit -framework AVFoundation -framework IOKit -framework ApplicationServices -o $lib/perm ../.github/try/perm.m || exit 1
codesign -f -s - $lib/perm
exe=$(find target/debug -type f -perm +111 -name 'voice_try-*' | grep -v '\.' | head -1)
app=/tmp/try/perm.app; mkdir -p $app/Contents/MacOS; cp "$exe" $app/Contents/MacOS/geode
cat > $app/Contents/Info.plist <<P
<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>try.perm</string><key>CFBundleName</key><string>Perm</string><key>CFBundleExecutable</key><string>geode</string>
<key>CFBundlePackageType</key><string>APPL</string><key>NSMicrophoneUsageDescription</key><string>So that others hear you.</string></dict></plist>
P
echo '<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>com.apple.security.device.audio-input</key><true/></dict></plist>' > /tmp/try/ent.plist
codesign -f -s - --options runtime --entitlements /tmp/try/ent.plist $app
cp -r $app /tmp/try/target.app; cp $lib/perm /tmp/try/target.app/Contents/MacOS/geode; sed -i '' 's/try.perm/try.target/' /tmp/try/target.app/Contents/Info.plist; codesign -f -s - /tmp/try/target.app
sys="/Library/Application Support/com.apple.TCC/TCC.db"; own="$HOME/Library/Application Support/com.apple.TCC/TCC.db"
rows() { for db in "$sys" "$own"; do sudo sqlite3 "$db" "select service,client,auth_value from access where client like 'try.%'"; done | tr '\n' ' '; echo; }
forget() { for db in "$sys" "$own"; do sudo sqlite3 "$db" "delete from access where client like 'try.%'"; done; sudo killall tccd 2>/dev/null; sleep 2; }
put() { sudo sqlite3 "$1" "insert or replace into access(service,client,client_type,auth_value,auth_reason,auth_version,indirect_object_identifier_type,indirect_object_identifier,flags) values('$2','$3',0,2,3,1,0,'UNUSED',0)"; }
grant() { for one in ListenEvent ScreenCapture Accessibility PostEvent; do put "$sys" kTCCService$one try.perm; done; put "$own" kTCCServiceMicrophone try.perm; sudo killall tccd 2>/dev/null; sleep 2; }
mic="(allow device-microphone)"; ask='(allow mach-lookup (global-name "com.apple.tccd"))'
n=0
go() { # how rules what
  n=$((n + 1)); local out=/tmp/try/perm-$n.txt from; from=$(date '+%Y-%m-%d %H:%M:%S'); : > $out
  echo "---- $3, $1 $2"
  open -W -n --stdout $out --stderr $out --env "GEODE_TRY_RULES=$2" $app --args $1 - $lib/perm $lib /tmp/try/own-perm $3 & local pid=$!; ( sleep 45; kill $pid 2>/dev/null ) &
  if [ $3 = take ]; then
    for i in $(seq 20); do grep -q TAKING $out && break; sleep 0.5; done
    osascript -e 'tell application "System Events" to set frontmost of (first process whose name is "geode" and (count of windows) > 0) to true' 2>&1; sleep 1
    osascript -e 'tell application "System Events" to keystroke "pelican 4711"' 2>&1
  fi
  if [ $3 = ask ] || [ $3 = camera ]; then for i in 1 2 3 4 5 6; do sleep 2.5; screencapture -x /tmp/try/perm-$n-$i.png; done; fi
  wait $pid; grep -v "Sharing is" $out
  log show --start "$from" --style compact --info --predicate 'process == "tccd" and (eventMessage contains "PROMPTING" or eventMessage contains "display_prompt" or eventMessage contains "Refusing" or eventMessage contains "attempted to access")' | grep "^20" | cut -c1-330 | sort -u -k 5 | head -12
  log show --start "$from" --style compact --predicate 'eventMessage contains "deny(" and eventMessage contains "perm("' | grep -o "deny([0-9]).*" | grep -v "file-read\|platform-policy" | sort | uniq -c | sort -rn | head -14
  echo "rows: $(rows)"
  pkill -x UserNotificationCenter; pkill -x universalAccessAuthWarn; true
}
open -n --stdout /tmp/try/target.txt /tmp/try/target.app --args target; sleep 4
tail -1 /tmp/try/target.txt
echo "######## what closes the listening to keys, when the app that starts the game may listen"
only() { forget; for one in "$@"; do put "$sys" kTCCService$one try.perm; done; put "$own" kTCCServiceMicrophone try.perm; sudo killall tccd 2>/dev/null; sleep 2; echo "rows: $(rows)"; }
only ListenEvent; go boxed "$mic" take
only Accessibility; go boxed "$mic" take
only ScreenCapture; go boxed "$mic" take
all="ListenEvent ScreenCapture Accessibility PostEvent"
for shut in "(deny hid-control)" '(deny mach-lookup (global-name "com.apple.iohideventsystem"))' '(deny iokit-open-user-client (iokit-user-client-class "IOHIDParamUserClient"))' '(deny mach-lookup (global-name "com.apple.windowserver.active"))' '(deny mach-lookup (global-name "com.apple.windowmanager.server"))'; do only $all; go boxed "$mic$shut" take; done
echo "######## taking leave away from somebody else"
for how in "boxed|$mic" "boxed|$mic$ask" "free|"; do forget; put "$own" kTCCServiceMicrophone try.target; put "$sys" kTCCServiceScreenCapture try.target; put "$own" kTCCServiceReminders try.target; sudo killall tccd; sleep 2; echo "before: $(rows)"; go "${how%%|*}" "${how#*|}" reset; done
echo "what was typed:"; tail -1 /tmp/try/target.txt
pkill -f target.app
exit 0
