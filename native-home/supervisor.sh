#!/bin/sh
# The existing root-enabled Homebrew service runs this fixed command.
set -u
owner=$1
owner_start=$2
session=$3
D=/media/developer/tvlauncher
APPID=org.sorgelig.tvlauncher.home
STOP=/tmp/tvlauncher-standalone-stop
child=
status=1
proc_start() {
    awk '{sub(/^.*\) /, ""); if ($1 != "Z" && $1 != "X") print $20}' "/proc/$1/stat" 2>/dev/null
}
owner_alive() {
    [ "$(proc_start "$owner")" = "$owner_start" ] &&
        tr '\000' '\n' < "/proc/$owner/environ" 2>/dev/null | grep -Fxq "APPID=$APPID"
}
child_alive() { [ -n "$child" ] && [ -n "$(proc_start "$child")" ]; }
finish() {
    trap - EXIT HUP INT TERM
    if child_alive; then
        echo "Stopping launcher PID $child (native entry ended)"
        touch "$STOP"
        n=0
        while child_alive && [ "$n" -lt 12 ]; do sleep 1; n=$((n+1)); done
        if child_alive; then
            kill -TERM -- "-$child" 2>/dev/null || kill -TERM "$child" 2>/dev/null || :
            sleep 2
            if child_alive; then
                kill -KILL -- "-$child" 2>/dev/null || kill -KILL "$child" 2>/dev/null || :
            fi
        fi
        wait "$child" 2>/dev/null || :
        rm -f "$STOP"
    elif [ -n "$child" ]; then
        wait "$child" 2>/dev/null || :
    fi
    printf '%s\n' "$status" > "$session/done"
}
trap finish EXIT
trap 'status=0; exit 0' HUP INT TERM
printf 'Supervisor started: owner=%s start=%s session=%s\n' "$owner" "$owner_start" "$session"
[ "$(id -u)" = 0 ] || exit 1
case "$owner:$owner_start" in *[!0-9:]*|:*|*:) exit 1;; esac
owner_alive || exit 1
exec 9>/var/run/tvlauncher-native-supervisor.lock || exit 1
flock -w 20 9 || exit 1
owner_alive || exit 1
cd "$D" || exit 1
[ -x ./tvlauncher ] || exit 1
[ ! -e /tmp/tvlauncher-home ] && [ ! -e /tmp/tvlauncher-home25-owned ] || exit 1
( flock -n 8 ) 8>>/tmp/tvlauncher-standalone.lock || exit 1
rm -f "$STOP"
export APPID TVLAUNCHER_STANDALONE=1 TVLAUNCHER_NATIVE_HOME=1
setsid ./tvlauncher </dev/null >"$session/launcher.log" 2>&1 9>&- &
child=$!
printf '%s\n' "$child" > "$session/launcher.pid"
n=0
while child_alive && owner_alive; do
    n=$((n+1)); printf '%s\n' "$n" > "$session/heartbeat"
    sleep 1
done
if owner_alive; then
    wait "$child"; status=$?
    echo "Launcher exited: $status"
    child=
    if [ "$status" -ne 0 ] && [ -f "$D/native-home.py" ]; then
        python3 "$D/native-home.py" crash 9>&- || :
    fi
else
    status=0
    echo 'Native entry disappeared; cleaning up launcher.'
fi
exit "$status"
