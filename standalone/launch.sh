#!/bin/sh
# Invoked by the installed icon through the rooted Homebrew Channel service.
# This is a session switch; never change boot on/off, NOBOOT or early startup.
set -eu
export PATH=/usr/bin:/usr/sbin:/bin:/sbin:$PATH
D=/media/developer/tvlauncher
[ "$(id -u)" = 0 ] || { echo 'Root-enabled Homebrew Channel required.' >&2; exit 1; }
if [ -x /var/lib/webosbrew/tvlauncher-runtime/tvlauncher ]; then
    if [ -f /var/lib/webosbrew/tvlauncher-native/enabled.json ]; then
        exec python3 /var/lib/webosbrew/tvlauncher-runtime/native-home.py toggle-stock
    fi
    exec luna-send -n 1 luna://com.webos.applicationManager/launch '{"id":"org.sorgelig.tvlauncher.home"}'
fi
[ -x "$D/tvlauncher" ] && [ -f "$D/takeover.sh" ] || { echo 'Install tvlauncher first.' >&2; exit 1; }
cd "$D"
exec 9>/tmp/tvlauncher-icon-toggle.lock
flock -w 15 9 || exit 1
if [ -f /var/lib/webosbrew/tvlauncher-native/enabled.json ]; then
    exec python3 "$D/native-home.py" toggle-stock
fi
if [ -f /tmp/tvlauncher-home ] || [ -f /tmp/tvlauncher-home25-owned ]; then
    sh "$D/takeover.sh" off
    exit
fi
if ! flock -n /tmp/tvlauncher-standalone.lock true; then
    # The native parent also stops its playback child before exiting.
    touch /tmp/tvlauncher-standalone-stop
    exit
fi
if [ ! -e "$D/NOBOOT" ] && sh "$D/takeover.sh" boot status; then
    sh "$D/takeover.sh" on
    exit
fi
sh "$D/takeover.sh" prepare
rm -f /tmp/tvlauncher-standalone-stop
# Give the shortcut's web card time to close before opening the native window.
(
    sleep 1
    exec 9>&-
    export TVLAUNCHER_STANDALONE=1 APPID=org.sorgelig.tvlauncher.native
    exec setsid "$D/tvlauncher"
) </dev/null >/tmp/tvlauncher-standalone-launch.log 2>&1 &
