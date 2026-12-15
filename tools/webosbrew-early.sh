#!/bin/sh
# Generic compositor-triggered early startup for rooted LG webOS.
# Tested probe design; no changes to firmware, systemd or tvlauncher itself.
set -eu
export PATH=/usr/bin:/usr/sbin:/bin:/sbin:$PATH
BASE=/var/lib/webosbrew
D=$BASE/early-start
HOOKS=$BASE/early-init.d
LS=/var/luna-service2
NAME=com.webos.service.webosbrewearly
MAPPER=$BASE/init.d/start_magic_mapper
BACKUP=$D/start_magic_mapper.original
TV=/media/developer/tvlauncher
PY=$(command -v python3 || command -v python)

config() {
    "$PY" - "$1" "$D/filter.js" <<'PYTHON'
import json, subprocess, sys
mode, path = sys.argv[1:]
key = 'com.webos.surfacemanager.keyFilters'
handler = 'webosbrewEarlyKey'
entry = {'handler': handler, 'file': path}
def call(method, payload):
    cmd = ['luna-send', '-n', '1', 'luna://com.webos.service.config/'+method,
           json.dumps(payload, separators=(',', ':'))]
    try:
        r = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                           stderr=subprocess.PIPE, text=True, timeout=15)
    except subprocess.TimeoutExpired as e:
        raise SystemExit(f'{method}: timeout; stdout={e.stdout!r}, stderr={e.stderr!r}')
    if r.returncode:
        raise SystemExit(f'{method}: exit {r.returncode}; stdout={r.stdout!r}, stderr={r.stderr!r}')
    try:
        result = json.loads(r.stdout)
    except ValueError:
        raise SystemExit(f'{method}: invalid JSON; stdout={r.stdout!r}, stderr={r.stderr!r}')
    if not result.get('returnValue'):
        raise SystemExit(f'{method}: {result!r}')
    return result
old = call('getConfigs', {'configNames':[key]})['configs'][key]
if not isinstance(old, list): raise SystemExit('Unexpected key-filter list')
if mode == 'status':
    print(json.dumps([x for x in old if x.get('handler') == handler], indent=2)); sys.exit(0)
new = [x for x in old if not (x.get('handler') == handler and x.get('file') == path)]
if mode == 'on':
    if any(x.get('handler') == handler for x in new): raise SystemExit('Conflicting filter handler')
    new.append(entry)
if new != old:
    call('setConfigs', {'configs':{key:new}})
    actual = call('getConfigs', {'configNames':[key]})['configs'][key]
    if actual != new: raise SystemExit('Filter verification failed: '+json.dumps(actual))
print('Filter '+mode)
PYTHON
}

case "${1:-status}" in
on)
    [ "$(id -u)" = 0 ] || { echo 'Run as root.' >&2; exit 1; }
    command -v flock >/dev/null || { echo 'flock is required.' >&2; exit 1; }
    [ -r "$MAPPER" ] && [ -f /home/root/magic_mapper.py ] || { echo 'Existing magic_mapper script or boot hook missing.' >&2; exit 1; }
    [ -x "$TV/tvlauncher" ] && [ -f "$TV/takeover.sh" ] || { echo 'tvlauncher or takeover.sh missing.' >&2; exit 1; }
    mkdir -p "$D" "$HOOKS" "$LS/services.d" "$LS/roles.d" "$LS/api-permissions.d" "$LS/manifests.d"
    # Refuse to overwrite unrelated hooks or a changed normal mapper hook.
    for h in 10-magic-mapper 20-tvlauncher-home; do
        if [ -e "$HOOKS/$h" ] || [ -L "$HOOKS/$h" ]; then
            grep -q '^# webosbrew-early managed hook$' "$HOOKS/$h" || { echo "Unmanaged hook: $HOOKS/$h" >&2; exit 1; }
        fi
    done
    if grep -q '^# webosbrew-early managed mapper wrapper$' "$MAPPER"; then
        [ -f "$BACKUP" ] || { echo 'Original mapper hook backup missing.' >&2; exit 1; }
    else
        if [ -e "$BACKUP" ]; then
            cmp -s "$MAPPER" "$BACKUP" || { echo 'Mapper hook changed since backup; inspect manually.' >&2; exit 1; }
        else
            cp -p "$MAPPER" "$BACKUP"
        fi
    fi
    # Do not dispatch while installing/updating. The late mapper wrapper remains usable.
    touch "$D/DISABLED"
    cat > "$D/dispatch.sh" <<'EOF'
#!/bin/sh
export PATH=/usr/bin:/usr/sbin:/bin:/sbin:$PATH
D=/var/lib/webosbrew/early-start
HOOKS=/var/lib/webosbrew/early-init.d
LOG=/tmp/webosbrew-early.log
[ ! -e "$D/DISABLED" ] || exit 0
# The compositor retries; this atomic mkdir permits only one dispatch per boot.
mkdir /tmp/webosbrew-early.once 2>/dev/null || exit 0
stamp() { cut -d' ' -f1 /proc/uptime; }
printf '[%s] early dispatcher invoked\n' "$(stamp)" >> "$LOG"
# If Homebrew's failsafe flag survived a previous crash, do not bypass it.
# The flag is also set during normal late startup: in that case simply let
# the existing fallback hooks run instead of racing them.
if [ -e /var/luna/preferences/webosbrew_failsafe ]; then
    printf '[%s] skipped: Homebrew failsafe/startup flag present\n' "$(stamp)" >> "$LOG"
    exit 0
fi
for hook in "$HOOKS"/*; do
    [ -f "$hook" ] && [ -x "$hook" ] || continue
    name=${hook##*/}
    case "$name" in *[!a-zA-Z0-9_-]*) continue;; esac
    # Each hook has an independent child and log. No waiting in LS2 service.
    nohup /bin/sh "$D/run-hook.sh" "$hook" </dev/null >> "$LOG" 2>&1 &
done
exit 0
EOF
    cat > "$D/run-hook.sh" <<'EOF'
#!/bin/sh
export PATH=/usr/bin:/usr/sbin:/bin:/sbin:$PATH
hook=$1
name=${hook##*/}
log=/tmp/webosbrew-early-$name.log
printf '[%s] starting %s (log: %s)\n' "$(cut -d' ' -f1 /proc/uptime)" "$name" "$log"
"$hook" </dev/null >> "$log" 2>&1
rc=$?
printf '[%s] %s exited %s\n' "$(cut -d' ' -f1 /proc/uptime)" "$name" "$rc"
exit "$rc"
EOF
    cat > "$D/mapper-worker.sh" <<'EOF'
#!/bin/sh
export PATH=/usr/bin:/usr/sbin:/bin:/sbin:$PATH
# Both early and ordinary hooks use the same lifetime lock.
exec 8>/tmp/webosbrew-magic-mapper.lock || exit 1
flock -n 8 || exit 0
# One process scans cmdline instead of launching readlink/tr/grep per PID.
if [ -x /usr/bin/python ]; then PY=/usr/bin/python; else PY=/usr/bin/python3; fi
printf '[%s] mapper worker acquired lock\n' "$(cut -d' ' -f1 /proc/uptime)"
"$PY" -u - <<'PYTHON'
import os, sys
script = '/home/root/magic_mapper.py'
for pid in os.listdir('/proc'):
    if not pid.isdigit(): continue
    try:
        with open('/proc/'+pid+'/cmdline','rb') as f:
            args = f.read().split(b'\0')
        if os.fsencode(script) not in args: continue
        exe = os.readlink('/proc/'+pid+'/exe')
        if os.path.basename(exe).startswith('python'):
            print('magic_mapper already running, PID '+pid)
            sys.exit(0)
    except OSError: pass
with open('/proc/uptime') as f:
    print('[%s] starting magic_mapper' % f.read().split()[0], flush=True)
os.execv(sys.executable,[sys.executable,'-u',script])
PYTHON
EOF
    cat > "$D/mapper-start.sh" <<'EOF'
#!/bin/sh
# The worker lock prevents concurrent instances; detached so run-parts never waits.
nohup /bin/sh /var/lib/webosbrew/early-start/mapper-worker.sh </dev/null >> /tmp/magic_mapper.log 2>&1 &
exit 0
EOF
    cat > "$HOOKS/10-magic-mapper" <<'EOF'
#!/bin/sh
# webosbrew-early managed hook
# Honor removal/disable of the normal mapper startup hook.
[ -x /var/lib/webosbrew/init.d/start_magic_mapper ] || exit 0
[ ! -e /var/lib/webosbrew/early-start/DISABLE_MAPPER ] || exit 0
exec /bin/sh /var/lib/webosbrew/early-start/mapper-start.sh
EOF
    cat > "$HOOKS/20-tvlauncher-home" <<'EOF'
#!/bin/sh
# webosbrew-early managed hook
export PATH=/usr/bin:/usr/sbin:/bin:/sbin:$PATH
D=/media/developer/tvlauncher
HOOK=/var/lib/webosbrew/init.d/20-tvlauncher-home
BASE=/var/lib/webosbrew/early-start
enabled() {
    [ ! -e "$BASE/DISABLED" ] && [ ! -e "$BASE/DISABLE_TVLAUNCHER" ] &&
    [ ! -e "$D/NOBOOT" ] && [ -x "$D/tvlauncher" ] &&
    [ "$(readlink "$HOOK" 2>/dev/null)" = "$D/boot.sh" ]
}
enabled || exit 0
# Wait briefly for SAM's Home metadata (no fixed delay if it is ready).
for i in 1 2 3 4 5 6 7 8; do
    enabled || exit 0
    info=$(python3 - <<'PYTHON'
import subprocess
try:
    r=subprocess.run(['luna-send','-n','1','luna://com.webos.applicationManager/getAppInfo','{"id":"com.webos.app.home"}'],stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,timeout=3)
    print(r.stdout.decode())
except subprocess.TimeoutExpired: pass
PYTHON
    )
    if printf '%s' "$info" | grep -Eq '"returnValue"[[:space:]]*:[[:space:]]*true' &&
       printf '%s' "$info" | grep -q '"appInfo"'; then
        enabled || exit 0
        # The existing takeover script serializes and adopts successful mounts.
        # Do not force Home over an active input; BOOT=1 matches normal boot.
        BOOT=1 /bin/sh "$D/takeover.sh" on
        exit $?
    fi
    sleep 1
done
echo 'SAM not ready; leaving takeover to normal boot hook.'
exit 1
EOF
    chmod 755 "$D/dispatch.sh" "$D/run-hook.sh" "$D/mapper-worker.sh" "$D/mapper-start.sh" "$HOOKS/10-magic-mapper" "$HOOKS/20-tvlauncher-home"
    cat > "$D/filter.js" <<'EOF'
var webosbrewEarlyTries = 0;
function webosbrewEarlyPing() {
    if (webosbrewEarlyTries >= 15) return;
    webosbrewEarlyTries++;
    try {
        lunaCall.send('com.webos.service.webosbrewearly', '/start', '{}', function () {});
    } catch (e) {}
    try { genericTimer.set(2000, webosbrewEarlyPing); } catch (e) {}
}
function init() { webosbrewEarlyPing(); }
function webosbrewEarlyKey() { return KeyPolicy.NextPolicy; }
EOF
    printf '[D-BUS Service]\nName=%s\nExec=%s/dispatch.sh\nType=dynamic\n' "$NAME" "$D" > "$LS/services.d/$NAME.service"
    printf '{"exeName":"%s/dispatch.sh","type":"regular","allowedNames":["%s"],"permissions":[{"service":"%s","inbound":["com.webos.starfish.keyfilters"],"outbound":[]}]}' "$D" "$NAME" "$NAME" > "$LS/roles.d/$NAME.json"
    printf '{"all":["%s/start"]}\n' "$NAME" > "$LS/api-permissions.d/$NAME.json"
    printf '{"id":"%s","version":"1.0.0","serviceFiles":["%s/services.d/%s.service"],"roleFiles":["%s/roles.d/%s.json"],"apiPermissionFiles":["%s/api-permissions.d/%s.json"]}\n' "$NAME" "$LS" "$NAME" "$LS" "$NAME" "$LS" "$NAME" > "$LS/manifests.d/$NAME.json"
    ls-control scan-volatile-dirs
    config on
    # Install wrapper only after filter setup succeeds. Preserve original in backup.
    cat > "$D/mapper-wrapper.new" <<'EOF'
#!/bin/sh
# webosbrew-early managed mapper wrapper
# Normal Homebrew fallback, sharing the early worker's lifetime lock.
exec /bin/sh /var/lib/webosbrew/early-start/mapper-start.sh
EOF
    chmod 755 "$D/mapper-wrapper.new"
    mv -f "$D/mapper-wrapper.new" "$MAPPER"
    rm -f "$D/DISABLED"
    echo 'Early startup installed. Remove old probe separately, then reboot.'
    ;;
off)
    # Disable first, even if the configuration bus is unavailable.
    if [ -d "$D" ]; then touch "$D/DISABLED"; fi
    if [ -f "$MAPPER" ] && grep -q '^# webosbrew-early managed mapper wrapper$' "$MAPPER"; then
        [ -f "$BACKUP" ] || { echo 'Original mapper hook backup missing; restore manually.' >&2; exit 1; }
        cp -p "$BACKUP" "$D/mapper-restore.new"
        mv -f "$D/mapper-restore.new" "$MAPPER"
    fi
    config off || { echo 'Dispatcher disabled and mapper restored; retry off to remove filter registration.' >&2; exit 1; }
    rm -f "$LS/services.d/$NAME.service" "$LS/roles.d/$NAME.json" "$LS/api-permissions.d/$NAME.json" "$LS/manifests.d/$NAME.json"
    ls-control scan-volatile-dirs
    for h in 10-magic-mapper 20-tvlauncher-home; do
        if [ -f "$HOOKS/$h" ] && grep -q '^# webosbrew-early managed hook$' "$HOOKS/$h"; then rm -f "$HOOKS/$h"; fi
    done
    if [ -d "$D" ]; then
        printf 'function init() {}\nfunction webosbrewEarlyKey() { return KeyPolicy.NextPolicy; }\n' > "$D/filter.js"
    fi
    echo 'Early startup disabled. Original normal boot hooks retained; reboot to unload cached filter.'
    ;;
status)
    config status || :
    if [ -e "$D/DISABLED" ]; then echo 'Early dispatcher disabled.'; fi
    for log in /tmp/webosbrew-early.log /tmp/webosbrew-early-10-magic-mapper.log /tmp/webosbrew-early-20-tvlauncher-home.log /tmp/magic_mapper.log /tmp/tvlauncher-boot.log; do
        if [ -f "$log" ]; then printf '\n--- %s ---\n' "$log"; tail -n 35 "$log"; fi
    done
    printf '\nCurrent uptime: '; cat /proc/uptime
    ;;
*) echo 'Usage: webosbrew-early.sh on|off|status' >&2; exit 2;;
esac
