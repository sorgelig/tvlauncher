#!/bin/sh
# tvlauncher Home integration: Flutter Home (webOS 25) and original legacy path.
# Packages include the original takeover-legacy.sh for native Home systems.
# Uses the existing boot.sh and installs the dedicated LS2 playback role if absent.
export PATH=/usr/bin:/usr/sbin:/bin:/sbin:$PATH
D=$(cd "$(dirname "$0")" && pwd)
LEGACY=$D/takeover-legacy.sh
ID=com.webos.app.home
HOME_DIR=/usr/palm/applications/$ID
STAGE=/tmp/tvlauncher-home25-app
MARK=/tmp/tvlauncher-home25-owned
COMMON_MARK=/tmp/tvlauncher-home
CRASHES=/tmp/tvlauncher-crashes
WATCH_PID=/tmp/tvlauncher-watch.pid
WATCH_LOG=/tmp/tvlauncher-watch.log
HOOK=/var/lib/webosbrew/init.d/20-tvlauncher-home
CYTV=/media/developer/cleanyourtv
MADE=$D/made-cytv-disable
ROLE=/var/luna-service2/roles.d/tvlauncher.role.json
MANIFEST=/var/luna-service2/manifests.d/tvlauncher.json
ROLE_ID=tvlauncher
if [ "$D" = /var/lib/webosbrew/tvlauncher-runtime ]; then
    ROLE=/var/luna-service2/roles.d/tvlauncher-runtime.role.json
    MANIFEST=/var/luna-service2/manifests.d/tvlauncher-runtime.json
    ROLE_ID=tvlauncher-runtime
fi
SAM=luna://com.webos.applicationManager
PAYLOAD='{"id":"com.webos.app.home"}'

say() { printf '%s\n' "$*"; }
fail() { say "ERROR: $*" >&2; return 1; }
stamp() { cut -d' ' -f1 /proc/uptime; }
# Avoid luna-send -w: on this firmware it has produced empty responses.
# Bound the call externally and retain stderr and the actual exit status.
call() {
    python3 - "$SAM/$1" "$2" "${3:-8}" <<'PYTHON'
import subprocess, sys
try:
    r = subprocess.run(['luna-send','-n','1',sys.argv[1],sys.argv[2]],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        timeout=float(sys.argv[3]))
except subprocess.TimeoutExpired as e:
    if e.stdout: sys.stdout.buffer.write(e.stdout)
    if e.stderr: sys.stderr.buffer.write(e.stderr)
    print('luna-send timed out: '+sys.argv[1], file=sys.stderr)
    sys.exit(124)
if r.stdout: sys.stdout.buffer.write(r.stdout)
if r.stderr: sys.stderr.buffer.write(r.stderr)
if r.returncode or not r.stdout:
    print('luna-send exit=%s, stdout bytes=%s: %s' % (r.returncode,len(r.stdout),sys.argv[1]),file=sys.stderr)
sys.exit(r.returncode or (0 if r.stdout else 1))
PYTHON
}
ok() { printf '%s\n' "$1" | grep -Eq '"returnValue"[[:space:]]*:[[:space:]]*true'; }
mounted() { grep -q " $HOME_DIR " /proc/mounts; }
owned() { [ -f "$MARK" ] && [ -f "$HOME_DIR/.tvlauncher-home25" ] && mounted; }

refresh() {
    expected=$1
    payload=$PAYLOAD
    if grep -q '"forceBlockSystemApp"' /etc/palm/schemas/sam/applicationManager.blockSystemApp.schema 2>/dev/null; then
        payload='{"id":"com.webos.app.home","forceBlockSystemApp":false}'
    fi
    say "[$(stamp)] Refreshing SAM: blockSystemApp"
    block=$(call blockSystemApp "$payload" 2>&1)
    say "$block"
    # Always attempt release, even when block fails or times out.
    say "[$(stamp)] Refreshing SAM: releaseBlockSystemApp"
    released=0
    for attempt in 1 2 3; do
        release=$(call releaseBlockSystemApp "$PAYLOAD" 2>&1)
        say "$release"
        if ok "$release" || printf '%s' "$release" | grep -Eiq 'not.{0,40}blocked'; then
            released=1; break
        fi
        sleep 1
    done
    [ "$released" = 1 ] || { fail 'Could not release Home in SAM'; return 1; }
    if ! ok "$block" && ! printf '%s' "$block" | grep -Eiq 'already.{0,40}blocked'; then
        fail 'blockSystemApp failed'; return 1
    fi
    for attempt in 1 2 3 4 5 6 7 8 9 10; do
        info=$(call getAppInfo "$PAYLOAD" 2>&1)
        if ok "$info" && printf '%s' "$info" | grep -Eq '"type"[[:space:]]*:[[:space:]]*"'"$expected"'"'; then
            if [ "$expected" = flutter ] || printf '%s' "$info" | grep -Eq '"main"[[:space:]]*:[[:space:]]*"[^" ]*tvlauncher"'; then
                say "[$(stamp)] SAM reports $expected Home."; return 0
            fi
        fi
        sleep 1
    done
    say "$info"
    fail "SAM did not report expected $expected Home"
}

# Scan procfs in one process, instead of spawning hundreds of utilities.
process_home() {
    python3 - "$1" "$D" "$HOME_DIR" "$STAGE" <<'PYTHON'
import os, signal, sys, json
mode, d, home, stage = sys.argv[1:]
paths = {p+'/tvlauncher' for p in (d,home,stage)}
found = False
for pid in os.listdir('/proc'):
    if not pid.isdigit(): continue
    try:
        with open('/proc/'+pid+'/cmdline','rb') as f:
            args = f.read().decode(errors='replace').rstrip('\0').split('\0')
        if not args or not args[0]: continue
        flutter = args[:3] == ['/usr/bin/flutter-client','-i','com.webos.app.home']
        if mode == 'stop-flutter':
            match = flutter
        else:
            exe = os.readlink('/proc/'+pid+'/exe').removesuffix(' (deleted)')
            match = exe in paths
            if mode == 'native-running' and match:
                # A hidden preload is not a successful foreground launch.
                if len(args) > 1 and args[1].startswith('--'): match = False
                if len(args) > 1:
                    try:
                        if json.loads(args[1]).get('reason') == 'preload': match = False
                    except (ValueError, AttributeError): pass
        if not match: continue
        if mode == 'native-running': found = True; break
        os.kill(int(pid),signal.SIGTERM)
    except (OSError, ValueError): continue
sys.exit(0 if mode != 'native-running' or found else 1)
PYTHON
}
stop_flutter_home() { process_home stop-flutter; }
stop_tvlauncher() { process_home stop-native; }
launch() {
    kind=${1:-flutter}
    for attempt in 1 2 3; do
        say "[$(stamp)] SAM launch ($kind), attempt $attempt"
        reply=$(call launch "$PAYLOAD" 8 2>&1)
        rc=$?
        say "[$(stamp)] launch exit=$rc: $reply"
        if ok "$reply"; then return 0; fi
        # SAM can time out after it has already spawned the process.
        if [ "$kind" = native ] && process_home native-running; then
            say "[$(stamp)] native Home process exists despite launch response."
            return 0
        fi
        [ "$attempt" = 3 ] || sleep 1
    done
    return 1
}
foreground() {
    call getForegroundAppInfo '{}' | sed -n 's/.*"appId"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p'
}
watch_alive() {
    [ -s "$WATCH_PID" ] || return 1
    pid=$(cat "$WATCH_PID")
    case "$pid" in ''|*[!0-9]*) return 1 ;; esac
    [ "$pid" -gt 1 ] || return 1
    [ -r "/proc/$pid/cmdline" ] || return 1
    tr '\000' '\n' < "/proc/$pid/cmdline" 2>/dev/null | grep -Fxq watch || return 1
    tr '\000' '\n' < "/proc/$pid/cmdline" 2>/dev/null | grep -Eq '(^|/)takeover\.sh$' || return 1
    kill -0 "$pid" 2>/dev/null
}
stop_watch() {
    if [ "${WATCHER:-}" != 1 ] && watch_alive; then kill "$pid" 2>/dev/null || :; fi
    rm -f "$WATCH_PID"
}
start_watch() {
    watch_alive && return 0
    rm -f "$CRASHES"
    # Do not let the detached watcher inherit the activation lock (fd 9).
    (exec 9>&-; exec sh "$D/takeover.sh" watch) </dev/null >>"$WATCH_LOG" 2>&1 &
    echo $! > "$WATCH_PID"
}
watch() {
    while sleep 2; do
        owned && [ -f "$COMMON_MARK" ] || exit 0
        now=$(date +%s)
        count=0
        if [ -f "$CRASHES" ]; then
            while read -r t; do
                case "$t" in ''|*[!0-9]*) continue ;; esac
                [ "$t" -le "$now" ] && [ $((now-t)) -le 60 ] && count=$((count+1))
            done < "$CRASHES"
        fi
        if [ "$count" -ge 3 ]; then
            say "$(date): three crashes in a minute; restoring LG Home."
            WATCHER=1 sh "$D/takeover.sh" off
            exit $?
        fi
    done
}
role_payload() {
        cat > "$1" <<JSON
{
    "exeName": "$D/tvlauncher",
    "type": "privileged",
    "allowedNames": [
        "",
        "tvlauncher.player",
        "com.webos.media.client.*",
        "com.webos.rm.client.*",
        "com.webos.pipeline.*",
        "com.webos.pipe.avmuteclient.*",
        "com.webos.vt.*",
        "com.webos.chromium.media.*",
        "com.webos.avconnector.*"
    ],
    "permissions": [
        {
            "service": "",
            "inbound": [
                "*"
            ],
            "outbound": [
                "*"
            ]
        },
        {
            "service": "tvlauncher.player",
            "inbound": [
                "*"
            ],
            "outbound": [
                "*"
            ]
        },
        {
            "service": "com.webos.media.client.*",
            "inbound": [
                "com.webos.media"
            ],
            "outbound": [
                "com.webos.media"
            ]
        },
        {
            "service": "com.webos.rm.client.*",
            "inbound": [
                "com.webos.media"
            ],
            "outbound": [
                "com.webos.media"
            ]
        },
        {
            "service": "com.webos.pipeline.*",
            "inbound": [
                "com.webos.pipelinectrl.*"
            ],
            "outbound": [
                "com.webos.pipelinectrl.*"
            ]
        },
        {
            "service": "com.webos.pipe.avmuteclient.*",
            "inbound": [],
            "outbound": [
                "com.webos.service.avmutemanager"
            ]
        },
        {
            "service": "com.webos.vt.*",
            "inbound": [
                "*"
            ],
            "outbound": [
                "*"
            ]
        },
        {
            "service": "com.webos.chromium.media.*",
            "inbound": [],
            "outbound": [
                "*"
            ]
        },
        {
            "service": "com.webos.avconnector.*",
            "inbound": [
                "com.webos.service.videooutput",
                "com.webos.service.audio"
            ],
            "outbound": [
                "com.webos.service.videooutput",
                "com.webos.service.audio",
                "com.webos.service.utp.extinputs"
            ]
        }
    ]
}
JSON
        [ "$?" = 0 ] || return 1
        cat > "$2" <<JSON
{
    "id": "$ROLE_ID",
    "version": "1.0.0",
    "roleFiles": [
        "$ROLE"
    ]
}
JSON
        [ "$?" = 0 ] || return 1
}
role_ready() {
    # Install only when both files are absent; never overwrite a working/custom role.
    if [ ! -e "$ROLE" ] && [ ! -e "$MANIFEST" ]; then
        case "$D" in
            /media/developer/tvlauncher|/var/lib/webosbrew/tvlauncher-runtime) ;;
            *) fail 'Unexpected installation directory'; return 1 ;;
        esac
        mkdir -p /var/luna-service2/roles.d /var/luna-service2/manifests.d || return 1
        role_payload "$ROLE.new" "$MANIFEST.new" || return 1
        mv "$ROLE.new" "$ROLE" || return 1
        mv "$MANIFEST.new" "$MANIFEST" || { rm -f "$ROLE"; return 1; }
        say 'Installed webOS 25 LS2 playback role.'
    fi
    [ -s "$ROLE" ] && [ -s "$MANIFEST" ] || {
        fail 'Dedicated LS2 playback role/manifest missing; restore the working files first.'; return 1;
    }
    # Do not change or broaden the previously tested playback permissions.
    ls-control scan-volatile-dirs >/dev/null 2>&1 || say 'Warning: LS2 rescan failed; existing role may still be active.'
}
role_remove() (
    # Compare with exactly the role this project generates, including v0.1.7.
    # Preserve a customized pair or any symlink rather than guessing ownership.
    tmp=$(mktemp -d /var/run/tvlauncher-role.XXXXXX) || exit 1
    trap 'rm -rf "$tmp"' EXIT
    role_payload "$tmp/role" "$tmp/manifest" || exit 1
    for pair in role manifest; do
        if [ "$pair" = role ]; then file=$ROLE; else file=$MANIFEST; fi
        if [ -L "$file" ] || { [ -e "$file" ] && { [ ! -f "$file" ] || ! cmp -s "$file" "$tmp/$pair"; }; }; then
            say "Preserving modified LS2 role/manifest: $file"
            exit 0
        fi
    done
    rm -f "$ROLE" "$MANIFEST" || exit 1
    ls-control scan-volatile-dirs >/dev/null 2>&1 || say 'Warning: LS2 rescan failed; removal will apply after reboot.'
)
restore() {
    if mounted; then
        owned || { fail 'Home is mounted by another integration; refusing to unmount'; return 1; }
        umount "$HOME_DIR" || umount -l "$HOME_DIR" || return 1
    elif [ ! -f "$MARK" ]; then
        say 'No webOS 25 takeover active.'; return 0
    fi
    mounted && { fail 'Home mount still active'; return 1; }
    stop_watch
    stop_tvlauncher
    refresh flutter || { say 'Recovery incomplete. Run off again or reboot fully.'; return 1; }
    rm -f "$MARK" "$COMMON_MARK" "$CRASHES"
    if [ -f "$D/debloat.sh" ]; then sh "$D/debloat.sh" off </dev/null >/dev/null 2>&1; fi
    if [ -f "$CYTV/watchdog.sh" ] && ! pgrep -f '[c]leanyourtv/watchdog.sh' >/dev/null; then
        (exec 9>&-; exec sh "$CYTV/watchdog.sh") </dev/null >/dev/null 2>&1 &
    fi
    launch || { say 'Stock manifest restored; press Home or reboot.'; return 1; }
    say 'Stock Home restored.'
}
activate() {
    if [ -n "${BOOT:-}" ] && [ -e "$D/NOBOOT" ]; then return 0; fi
    [ ! -f /var/lib/webosbrew/tvlauncher-native/enabled.json ] || { fail 'Disable native Home first'; return 1; }
    [ -x "$D/tvlauncher" ] || { fail 'tvlauncher executable missing'; return 1; }
    if owned; then
        # Adopt the already working takeover25.sh mount without restarting it.
        touch "$COMMON_MARK" || return 1
        start_watch
        say 'webOS 25 Home takeover already active (adopted).'
        return 0
    fi
    if mounted || [ -f "$MARK" ]; then fail 'Existing mount or unfinished takeover; use status/off first'; return 1; fi
    grep -Eq '"type"[[:space:]]*:[[:space:]]*"flutter"' "$HOME_DIR/appinfo.json" || { fail 'Stock Home is not Flutter'; return 1; }
    [ ! -e "$COMMON_MARK" ] || { fail 'Another takeover marker exists'; return 1; }
    say "[$(stamp)] takeover started (BOOT=${BOOT:-0})"
    role_ready || return 1
    fg=$(foreground)
    say "[$(stamp)] initial foreground: ${fg:-unknown}"
    mkdir -p "$STAGE" || return 1
    ln -sf "$D/tvlauncher" "$STAGE/tvlauncher" || return 1
    for f in icon.png splash.png; do
        [ ! -f "$HOME_DIR/$f" ] || cp "$HOME_DIR/$f" "$STAGE/$f" || return 1
    done
    cat > "$STAGE/appinfo.json" <<'JSON'
{
    "id": "com.webos.app.home",
    "version": "2.0.0",
    "vendor": "tvlauncher",
    "title": "Home",
    "type": "native",
    "main": "tvlauncher",
    "icon": "icon.png",
    "largeIcon": "icon.png",
    "visible": false,
    "appCategory": ["home"],
    "resolution": "1920x1080",
    "noSplashOnLaunch": true,
    "nativeLifeCycleInterfaceVersion": 2,
    "handlesRelaunch": false,
    "lockable": false,
    "requiredACG": ["application.launcher", "application.query", "lunabus.query"]
}
JSON
    [ "$?" = 0 ] || return 1
    touch "$STAGE/.tvlauncher-home25" || return 1
    touch "$MARK" || return 1
    stop_tvlauncher
    if ! mount --bind "$STAGE" "$HOME_DIR"; then rm -f "$MARK"; return 1; fi
    if [ -f "$CYTV/watchdog.sh" ]; then
        pkill -f '[c]leanyourtv/watchdog.sh' 2>/dev/null || :
    fi
    if ! owned || ! refresh native; then
        say 'Activation failed; restoring stock Home.'; restore; return 1
    fi
    stop_flutter_home
    sleep 1
    touch "$COMMON_MARK" || { restore; return 1; }
    # At boot, respect an already active input/application.
    if [ -z "${BOOT:-}" ] || [ -z "$fg" ] || [ "$fg" = "$ID" ]; then
        if ! launch native; then
            say 'Launch failed; restoring stock Home.'; restore; return 1
        fi
    fi
    start_watch
    if [ -f "$D/debloat.sh" ]; then sh "$D/debloat.sh" apply </dev/null >/dev/null 2>&1; fi
    say 'webOS 25 Home takeover active.'
}
# Keep the original GUI startup switch and boot.sh contract.
boot25() {
    case "${1:-status}" in
        on)
            [ -d /var/lib/webosbrew ] || { fail 'webosbrew startup directory missing'; return 1; }
            [ ! -f /var/lib/webosbrew/tvlauncher-native/enabled.json ] || { fail 'Disable native Home first'; return 1; }
            [ -f "$D/boot.sh" ] || { fail 'Original boot.sh missing'; return 1; }
            role_ready || return 1
            if mounted && ! owned; then fail 'Home mounted by another integration'; return 1; fi
            if [ -e "$HOOK" ] || [ -L "$HOOK" ]; then
                [ "$(readlink "$HOOK")" = "$D/boot.sh" ] || { fail 'Unexpected existing boot hook'; return 1; }
            fi
            mkdir -p /var/lib/webosbrew/init.d || return 1
            chmod 755 "$D/boot.sh" || return 1
            if [ -d "$CYTV" ] && [ ! -e "$CYTV/DISABLE" ]; then
                touch "$CYTV/DISABLE" && touch "$MADE" || return 1
            fi
            ln -sf "$D/boot.sh" "$HOOK" || return 1
            rm -f "$D/NOBOOT"
            if owned; then touch "$COMMON_MARK" && start_watch; fi
            say 'Start as Home enabled (normal webosbrew boot hook; no early-start filter).'
            ;;
        off)
            if [ -e "$HOOK" ] || [ -L "$HOOK" ]; then
                [ "$(readlink "$HOOK")" = "$D/boot.sh" ] || { fail 'Unexpected existing boot hook'; return 1; }
                rm -f "$HOOK" || return 1
            fi
            if [ -f "$MADE" ]; then rm -f "$CYTV/DISABLE" "$MADE"; fi
            say 'Start as Home disabled.'
            ;;
        status) [ -L "$HOOK" ] ;;
        *) fail 'Usage: takeover.sh boot on|off|status'; return 2 ;;
    esac
}
# The secure runtime only needs playback preparation, never a bind mount.
if [ "$D" = /var/lib/webosbrew/tvlauncher-runtime ]; then
    case "${1:-}" in prepare|unprepare) ;; *) fail "Native runtime supports prepare/unprepare only"; exit 1 ;; esac
    exec 9>/tmp/tvlauncher-home25.lock || exit 1
    flock -w 20 9 || exit 1
    case "$1" in prepare) role_ready ;; unprepare) role_remove ;; esac
    exit $?
fi
# Stock Flutter Home or the currently mounted, previously tested replacement.
# Never select the legacy executable method just because our mounted manifest is native.
if [ -f "$MARK" ] || [ -f "$HOME_DIR/.tvlauncher-home25" ] ||
    grep -Eq '"type"[[:space:]]*:[[:space:]]*"flutter"' "$HOME_DIR/appinfo.json" 2>/dev/null; then
    case "${1:-status}" in
        watch) watch; exit $? ;;
        early) exit 0 ;; # legacy early path is deliberately not used on Flutter Home
        status)
            if mounted; then grep " $HOME_DIR " /proc/mounts; else say 'Home directory is not bind-mounted.'; fi
            owned && say 'webOS 25 takeover active.'
            [ -L "$HOOK" ] && say 'Start as Home enabled.'
            call getAppInfo "$PAYLOAD"; exit $? ;;
    esac
    # Serialize changes from GUI, boot and crash recovery.
    exec 9>/tmp/tvlauncher-home25.lock || exit 1
    command -v flock >/dev/null 2>&1 || { fail 'flock is required for safe Home operations'; exit 1; }
    flock -w 90 9 || { fail 'Another Home operation is running'; exit 1; }
    case "${1:-status}" in
        prepare) role_ready ;;
        on) activate ;;
        off) restore ;;
        boot) boot25 "${2:-status}" ;;
        *) say 'Usage: takeover.sh on|off|status|boot on|off|status'; exit 2 ;;
    esac
else
    [ "${1:-}" != prepare ] || exit 0
    [ -f "$LEGACY" ] || { fail 'Legacy takeover script missing'; exit 1; }
    exec sh "$LEGACY" "$@"
fi
