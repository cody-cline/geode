#!/bin/bash
# Temporary: what a mod does of its own accord on a Mac, in a sandbox and without one.
arch=$([ "$(uname -m)" = arm64 ] && echo -arm64)
jdk=$([ -n "$arch" ] && echo "$JAVA_HOME_21_arm64" || echo "$JAVA_HOME_21_X64")
lib=/tmp/try/lib; mkdir -p $lib /tmp/try/shots
for one in lwjgl lwjgl-glfw lwjgl-tinyfd; do for kind in "" "-natives-macos$arch"; do
  curl -sfL -o "$lib/$one$kind.jar" "https://repo1.maven.org/maven2/org/lwjgl/$one/3.3.3/$one-3.3.3$kind.jar"
done; done
curl -sfL -o $lib/text2speech.jar https://libraries.minecraft.net/com/mojang/text2speech/1.17.9/text2speech-1.17.9.jar
curl -sfL -o $lib/jna.jar https://repo1.maven.org/maven2/net/java/dev/jna/jna/5.14.0/jna-5.14.0.jar
curl -sfL -o $lib/jna-platform.jar https://repo1.maven.org/maven2/net/java/dev/jna/jna-platform/5.14.0/jna-platform-5.14.0.jar
echo "who else may ask about permissions:"; grep -ln "com.apple.tccd" /System/Library/Sandbox/Profiles/*.sb; grep -n -B2 -A2 '"com.apple.tccd' /System/Library/Sandbox/Profiles/application.sb /System/Library/Sandbox/Profiles/appsandbox-common.sb 2>/dev/null | head -20
curl -sfL -o $lib/slf4j.jar https://repo1.maven.org/maven2/org/slf4j/slf4j-api/2.0.9/slf4j-api-2.0.9.jar
curl -sfL -o $lib/objc.jar https://repo1.maven.org/maven2/ca/weblite/java-objc-bridge/1.1/java-objc-bridge-1.1.jar
"$jdk/bin/javac" -nowarn -cp "$lib/*" -d $lib ../.github/try/Holes.java
cp="$lib:$(ls $lib/*.jar | tr '\n' ':')"
exe=$(ls -t $(find target/debug -type f -perm +111 -name 'voice_try-*' | grep -v '\.') | head -1)
echo 'to pick' > /tmp/try/pick.txt
# Somebody whose Discord is running, as far as its socket goes.
python3 -c "
import socket,os
at=os.environ['TMPDIR']+'/discord-ipc-0'
s=socket.socket(socket.AF_UNIX); s.bind(at); s.listen()
while True: s.accept()" & discord=$!
for how in free boxed; do
  echo "==== $how"
  own=/tmp/try/own-$how; mkdir -p $own; log=/tmp/try/$how.txt
  printf 'from outside' | pbcopy
  since=$(date '+%Y-%m-%d %H:%M:%S')
  # Neither AWT nor GLFW can have the first thread while the other has it, so GLFW goes by itself.
  "$exe" $how - "$jdk/bin/java" $lib $own -cp "$cp" -Dpick=/tmp/try/pick.txt Holes > $log 2>&1 & pid=$!
  seen=""
  for i in $(seq 1 400); do
    kill -0 $pid 2>/dev/null || break; sleep 1
    for word in LISTENING COPIED DIALOG; do
      n=$(grep -c $word $log); case "$seen" in *"$word$n "*) continue;; esac; [ "$n" = 0 ] && continue; seen="$seen$word$n "
      case $word in
        LISTENING) sleep 2; for url in http://localhost:25598/own http://localhost:25597/all http://127.0.0.1:25597/all4; do echo "outside, curl $url: $(curl -s -m 8 $url)"; done;;
        COPIED) echo "outside, an image was copied: $(osascript -e 'clipboard info')";;
        DIALOG) sleep 3; screencapture -x /tmp/try/shots/$how-dialog-$n.png; osascript -e 'tell application "System Events" to key code 53';;
      esac
    done
  done
  kill -0 $pid 2>/dev/null && { echo "still running, stopped"; kill $pid; }
  grep -v 'Sharing is only' $log
  "$exe" $how - "$jdk/bin/java" $lib $own -XstartOnFirstThread -cp "$cp" Holes glfw 2>&1 | grep -v 'Sharing is only' & pid=$!
  sleep 8; echo "outside, clipboard: $(pbpaste)"; ( sleep 30; kill $pid 2>/dev/null ) & wait $pid
  echo "== refused by macOS"
  log show --start "$since" --style compact --predicate 'eventMessage CONTAINS "deny(" AND (eventMessage CONTAINS "java" OR process == "sandboxd" OR process == "kernel")' 2>/dev/null | grep -o 'Sandbox: .*' | sed -E 's/\([0-9]+\)//' | sort | uniq -c | sort -rn | head -80
done
kill $discord
