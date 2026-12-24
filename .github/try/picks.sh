#!/bin/bash
# Temporary: the windows for a mod's files, by Geode's own code, with something else in front.
mkdir -p /tmp/try/shots "/tmp/try/her files"; cd "/tmp/try/her files"; echo one > one.txt; echo two > two.txt; echo x > other.png; cd - > /dev/null
exe=$(ls -t $(find target/debug -type f -perm +111 -name 'pick_try-*' | grep -v '\.') | head -1)
front() { lsappinfo info -only name "$(lsappinfo front)"; }
keys() { osascript -e "tell application \"System Events\" to $1" 2>&1 | head -2; }
export PICK_WAIT=10
[ "$1" = ask ] && only=ask
for all in open: many: save: open:shown save:shown open:hidden save:hidden; do
  [ -n "$only" ] && break
  how=${all%:*}; export PICK_WINDOW=${all#*:}; [ -z "$PICK_WINDOW" ] && unset PICK_WINDOW
  echo "== $how, own window: $PICK_WINDOW"; name=$how-$PICK_WINDOW
  "$exe" $how "/tmp/try/her files" > /tmp/try/$how.txt 2>&1 & p=$!
  sleep 3; open -a TextEdit "/tmp/try/her files/two.txt"; sleep 4; echo "in front before: $(front)"
  sleep 8; echo "in front after: $(front)"; screencapture -x /tmp/try/shots/$name-0.png
  # With Geode's own window there the keyboard stays with the game until somebody clicks.
  [ "$PICK_WINDOW" = shown ] && {
    # In the middle of its top edge, wherever the system put it.
    osascript -l JavaScript -e '
      ObjC.import("CoreGraphics");
      const all = Application("System Events").processes.whose({name: {_beginsWith: "pick_try"}})[0].windows();
      const [x, y] = all[0].position(), [w] = all[0].size();
      const to = $.CGPointMake(x + w / 2, y + 14);
      for (const [kind, wait] of [[5, 0.2], [1, 0.1], [2, 0.1]]) { $.CGEventPost(0, $.CGEventCreateMouseEvent($(), kind, to, 0)); delay(wait); }
      all.map(it => it.name() + " " + it.position() + " " + it.size()).join("; ")' 2>&1 | head -4
    sleep 1; echo "in front after a click: $(front)"
  }
  [ $how = save ] || { keys 'keystroke "one"'; sleep 1; }
  [ $how = many ] && keys 'keystroke "a" using command down'
  sleep 1; keys 'key code 36'; sleep 4; screencapture -x /tmp/try/shots/$name-1.png
  keys 'key code 53'; sleep 3; echo "in front in the end: $(front)"
  cat /tmp/try/$how.txt; sleep 5; kill $p 2>/dev/null; wait $p; echo "exit code $?"
done
for keys in slow 36 53 49; do
  echo "== the question, key $keys"
  "$exe" ask "/tmp/try/her files" > /tmp/try/ask.txt 2>&1 & p=$!
  sleep 3; open -a TextEdit "/tmp/try/her files/two.txt"; sleep 5; echo "in front before: $(front)"
  sleep 6; echo "in front after: $(front)"; screencapture -x /tmp/try/shots/ask-$keys.png
  if [ $keys = slow ]; then osascript -e 'tell application "System Events" to tell process "UserNotificationCenter" to get {name of buttons, value of static texts} of window 1' 2>&1
    osascript -e 'tell application "System Events" to tell process "UserNotificationCenter" to click button "Give a copy" of window 1' 2>&1
  else for n in 1 2 3; do keys "key code $keys"; sleep 2; done; fi
  sleep 2; echo "in front in the end: $(front)"; cat /tmp/try/ask.txt; sleep 4; kill $p 2>/dev/null; wait $p
  # Those that no key closed.
  for n in 1 2 3; do osascript -e 'tell application "System Events" to tell process "UserNotificationCenter" to click button 2 of window 1' 2>/dev/null; sleep 1; done
done
pkill -x TextEdit
