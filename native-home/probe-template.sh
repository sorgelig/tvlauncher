#!/bin/sh
# The native entry lives as long as its root supervisor.
exec >>/tmp/tvlauncher-native-launch.log 2>&1
printf '\n=== tvlauncher native Home ===\n'
date
printf 'APPID=%s\nargv=%s\n' "$APPID" "$*"
owner=$$
start=$(awk '{sub(/^.*\) /, ""); print $20}' "/proc/$owner/stat" 2>/dev/null)
case "$start" in ''|*[!0-9]*) exit 1;; esac
trap 'exit 0' HUP INT TERM
URI=luna://org.webosbrew.hbchannel.service/exec
BODY=$(printf '%s' @BODY@ | sed "s/@OWNER@/$owner/g; s/@START@/$start/g")
reply=$(luna-send-pub -n 1 -w 10000 "$URI" "$BODY" 2>&1)
session=$(printf '%s\n' "$reply" | sed -n 's/.*"stdoutString":"session=\(\/tmp\/tvlauncher-native-session\.[a-zA-Z0-9]*\)\\n".*/\1/p')
case "$session" in /tmp/tvlauncher-native-session.*) ;; *) printf 'Bridge failed: %s\n' "$reply"; exit 1;; esac
printf 'Session: %s; owner=%s start=%s\n' "$session" "$owner" "$start"
last=; stale=0; limit=90
while [ -d "$session" ]; do
    if [ -f "$session/done" ]; then
        printf 'Supervisor done: %s\n' "$(cat "$session/done")"
        exit 0
    fi
    beat=$(cat "$session/heartbeat" 2>/dev/null)
    if [ -n "$beat" ] && [ "$beat" != "$last" ]; then
        last=$beat; stale=0
        if [ "$beat" = deploy ]; then limit=90; else limit=20; fi
    else
        stale=$((stale+1))
        [ "$stale" -lt "$limit" ] || exit 1
    fi
    sleep 1
done
exit 1
