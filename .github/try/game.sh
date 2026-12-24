#!/bin/bash
# Temporary: the real game on a Mac by the scripts named, with a sound card that is not there.
export GEODE_HOME=/tmp/try/geode; mkdir -p /tmp/try/lib /tmp/try/shots $GEODE_HOME /tmp/try/out
mkdir -p $GEODE_HOME/java; for v in 17 21 25; do from=JAVA_HOME_${v}_arm64; from=${!from}; [ -n "$from" ] && [ ! -d $GEODE_HOME/java/temurin-$v ] && cp -R "$from" $GEODE_HOME/java/temurin-$v && touch $GEODE_HOME/java/temurin-$v/.geode-unpacked && echo "own Java $v"; done
arch=$([ "$(uname -m)" = arm64 ] && echo -arm64)
jdk=$([ -n "$arch" ] && echo "$JAVA_HOME_21_arm64" || echo "$JAVA_HOME_21_X64")
for one in lwjgl lwjgl-openal lwjgl-glfw lwjgl-sdl; do for kind in "" "-natives-macos$arch"; do
  curl -sfL -o "/tmp/try/lib/$one$kind.jar" "https://repo1.maven.org/maven2/org/lwjgl/$one/3.4.3/$one-3.4.3$kind.jar"
done; done
clang -fobjc-arc -framework AppKit -o /tmp/try/lib/win ../.github/try/win.m
osascript -e 'tell application "System Events" to tell process "UserNotificationCenter" to click button "Allow" of window 1' 2>&1
"$jdk/bin/javac" -cp "/tmp/try/lib/*" -d /tmp/try/lib ../.github/try/Try.java
cp="/tmp/try/lib:$(ls /tmp/try/lib/*.jar | tr '\n' ':')"
export GEODE_TRY_LOUD="'$jdk/bin/java' -Dhear='Background Music' -cp '$cp' Try openal 2>&1 | sed 's/.*peak /loudest /'"
( while true; do screencapture -x "/tmp/try/shots/$(date +%H%M%S).png"; sleep 6; done ) & shots=$!
exe=$(ls -t $(find target/debug -type f -perm +111 -name 'game_try-*' | grep -v '\.') | head -1)
# macOS asks whether this program may have the microphone. Here that is answered with Allow, and only that.
( while true; do osascript -e 'tell application "System Events" to tell process "UserNotificationCenter"
  repeat with w in windows
    set said to value of static texts of w as text
    if said contains "microphone" then
      click button "Allow" of w
      return said
    end if
  end repeat
end tell' 2>/dev/null | grep . | sed "s/^/$(date +%H:%M:%S) allowed: /" >> /tmp/try/out/allowed.txt; sleep 2; done ) & allow=$!
cp ../.github/try/Drag.java /tmp/try/; rm -f /tmp/try/hands.*; mkfifo /tmp/try/hands.in /tmp/try/hands.out
"$exe" hands < /tmp/try/hands.in > /tmp/try/hands.out 2>/tmp/try/hands.txt & helping=$!
for one in "$@"; do
  echo "######## $one $(date +%H:%M:%S)"
  tone=; case $one in voice*) "$jdk/bin/java" -Dplay="Background Music" -cp "$cp" Try tone > /tmp/try/tone.txt 2>&1 & tone=$!;; esac
  GEODE_TRY_HANDS=/tmp/try/hands "$exe" ../.github/try/scripts/$one.txt /tmp/try/out/$one 2>&1
  [ -n "$tone" ] && kill $tone
done
kill $shots $helping $allow; echo "granted here:"; cat /tmp/try/out/allowed.txt; cat /tmp/try/hands.txt
exit 0
