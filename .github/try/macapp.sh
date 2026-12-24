#!/bin/bash
# Temporary: Geode itself on a Mac, started in every way there is.
mkdir -p /tmp/try/shots; ps -o pid,ppid,comm -p $$
cat > /tmp/try/who.c <<'C'
#include <stdio.h>
#include <stdlib.h>
int responsibility_get_pid_responsible_for_pid(int); int proc_pidpath(int, char *, unsigned);
int main(int n, char **a) { for (int i = 1; i < n; i++) { int p = atoi(a[i]), r = responsibility_get_pid_responsible_for_pid(p); char s[4096] = "gone"; proc_pidpath(r, s, 4096); printf("pid %d is answered for by %d %s\n", p, r, r == p ? "ITSELF" : s); } }
C
clang -Wno-everything -o /tmp/try/who /tmp/try/who.c || exit 1
/tmp/try/who $$
exe=$(ls -t $(find target/debug -type f -perm +111 -name 'voice_try-*' | grep -v '\.') | head -1)
echo "######## in place, once, with everything it was given"
export GEODE_TRY_ITSELF=exit
"$exe" one 'two three' '' $'a\nb' 'ü' & p=$!; wait $p; echo "exit code $?, and the pid a shell knows it by: $p"
echo "-- when it was started over already"; GEODE_ANSWERS_FOR_ITSELF=1 "$exe" one; echo "exit code $?"
echo "-- after an update, whose old one is gone"; GEODE_TRY_ITSELF=again "$exe" one; echo "exit code $?"; sleep 3
unset GEODE_TRY_ITSELF
app=$(find target -name 'Geode.app' -maxdepth 6 | head -1); echo "$app"; rm -rf /Applications/Geode.app; cp -R "$app" /Applications/
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f /Applications/Geode.app
bin=/Applications/Geode.app/Contents/MacOS/geode
all() { pgrep -fl "MacOS/geode|debug/geode"; }
shot() { screencapture -x /tmp/try/shots/$1.png; }
restarted() { ps eww -p $1 -o command= | tr ' ' '\n' | grep -c GEODE_ANSWERS; }
echo "######## Geode from a Terminal, and a link while it runs"
export GEODE_HOME=/tmp/try/g1
"$bin" > /tmp/try/g1.txt 2>&1 & p=$!; sleep 12; shot 1-terminal
/tmp/try/who $p; echo "started over: $(restarted $p)"; all
open 'geode://nonsense-while-it-runs'; sleep 4; all; grep -h "geode://" $GEODE_HOME/logs/*.log
kill -TERM $p; wait $p; echo "exit code $? after TERM"; all; cat /tmp/try/g1.txt | head
"$bin" > /tmp/try/g1b.txt 2>&1 & p=$!; sleep 6; kill -INT $p; sleep 2; all || echo "gone after INT"; pkill -f MacOS/geode
unset GEODE_HOME
echo "######## a link that starts it"
launchctl setenv GEODE_HOME /tmp/try/g2
open 'geode://nonsense-that-starts-it'; sleep 12; shot 2-link; p=$(pgrep -f MacOS/geode); all; /tmp/try/who $p; echo "started over: $(restarted $p)"; grep -h "geode://" /tmp/try/g2/logs/*.log
pkill -f MacOS/geode; sleep 2; launchctl unsetenv GEODE_HOME
echo "######## npm run tauri dev"
export GEODE_HOME=/tmp/try/g3
( cd .. && npm run tauri dev > /tmp/try/dev.txt 2>&1; echo "npm ended with $?" >> /tmp/try/dev.txt ) &
for i in $(seq 180); do pgrep -f debug/geode > /dev/null && break; sleep 5; done; sleep 15; shot 3-dev; p=$(pgrep -f debug/geode | tail -1); all; ps -o pid,ppid,command -p $p; /tmp/try/who $p; echo "started over: $(restarted $p)"
kill -TERM $p; sleep 6; tail -12 /tmp/try/dev.txt; ls /tmp/try/g3 /tmp/try/g3/logs
exit 0
