#!/bin/sh
D=$(dirname "$(readlink -f "$0")")
if [ "$D" = /var/lib/webosbrew/tvlauncher-runtime ]; then
    action=watch
    lock=/var/run/tvlauncher-runtime-guard.lock
else
    [ -f /var/lib/webosbrew/tvlauncher-native/enabled.json ] || exit 0
    action=guard
    lock=/var/run/tvlauncher-native-guard.lock
fi
(
    exec 8>"$lock"
    if [ "${1:-}" = restart ]; then
        flock -w 5 8 || exit 0
    else
        flock -n 8 || exit 0
    fi
    exec setsid python3 "$D/native-home.py" "$action"
) </dev/null >>/tmp/tvlauncher-native-guard.log 2>&1 &
exit 0
