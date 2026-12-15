#!/bin/sh
D=$(dirname "$(readlink -f "$0")")
[ -f /var/lib/webosbrew/tvlauncher-native/enabled.json ] || exit 0
(
    exec 8>/var/run/tvlauncher-native-guard.lock
    flock -n 8 || exit 0
    exec setsid python3 "$D/native-home.py" guard
) </dev/null >>/tmp/tvlauncher-native-guard.log 2>&1 &
exit 0
