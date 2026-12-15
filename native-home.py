#!/usr/bin/env python3
"""Manage the opt-in native Home. No service restart or automatic reboot."""
import contextlib
import fcntl
import json
import os
import shutil
import signal
import stat
from pathlib import Path
import subprocess
import sys
import tempfile
import time

D = Path(__file__).resolve().parent
DATA = Path("/media/developer/tvlauncher")
LEGACY_GUARD = DATA / "native-home-guard.sh"
APP = "org.sorgelig.tvlauncher.home"
LG = "com.webos.app.home"
AM = "luna://com.webos.applicationManager/"
SP = "luna://com.webos.service.systemprofile/"
STOCK = Path("/etc/palm/bootd.json")
RULES = Path("/var/luna/preferences/bootd.json")
PROFILE = Path("/var/webos-profile/override/tvlauncher_native_test_profile.json")
STATE = Path("/var/lib/webosbrew/tvlauncher-native")
ENABLED = STATE / "enabled.json"
GUARD = Path("/var/lib/webosbrew/init.d/25-tvlauncher-native")
RUNTIME = Path("/var/lib/webosbrew/tvlauncher-runtime")
RUNTIME_GUARD = Path("/var/lib/webosbrew/init.d/26-tvlauncher-runtime")
SUPERVISOR_LOCK = Path("/var/run/tvlauncher-native-supervisor.lock")
UNINSTALL_GRACE = 60
POLL_INTERVAL = 15
HOME_CHECK_INTERVAL = 60
NOBOOT = DATA / "NOBOOT"
APPINFO = Path("/media/developer/apps/usr/palm/applications") / APP / "appinfo.json"
CRASHES = Path("/tmp/tvlauncher-native-crashes.json")

def read(path):
    return json.loads(path.read_text())

def write(path, obj):
    fd, name = tempfile.mkstemp(prefix="." + path.name + ".", dir=path.parent)
    try:
        with os.fdopen(fd, "w") as f:
            json.dump(obj, f, indent=4)
            f.write("\n")
            f.flush()
            os.fsync(f.fileno())
            os.fchmod(f.fileno(), 0o600 if path.parent == STATE else 0o644)
        os.replace(name, path)
    finally:
        if os.path.exists(name):
            os.unlink(name)

def luna(uri, args, identity=None):
    cmd = ["luna-send", "-n", "1"]
    if identity:
        cmd += ["-a", identity]
    result = subprocess.run(cmd + [uri, json.dumps(args)], capture_output=True,
                            text=True, timeout=10, check=True)
    value = json.loads(result.stdout)
    if not value.get("returnValue"):
        raise RuntimeError(str(value))
    return value

def profiles():
    return luna(SP + "getProfiles", {"names": ["defaultApps", "idleApp"]},
                "com.webos.applicationManager")["profiles"]

def select(app):
    luna(AM + "setDefaultApp", {"category": "home", "appId": app})

def rescan():
    luna(SP + "debug/rescan", {})

def launch(app):
    luna(AM + "launch", {"id": app})

def verify(app):
    p = profiles()
    return p["defaultApps"]["categories"]["home"] == app and p["idleApp"]["appId"] == app

def desired(p):
    default = {k: v for k, v in p["defaultApps"].items() if not k.startswith("_")}
    default["categories"] = dict(default["categories"], home=APP)
    idle = {k: v for k, v in p["idleApp"].items() if not k.startswith("_")}
    idle.update(support=True, appId=APP)
    rules = read(STOCK)
    reasons = rules["common"]["firstAppByPowerOnReason"]
    if (reasons.get("remoteKey"), reasons.get("localKey"), reasons.get("upDownKey")) != (
            "{LAST_APP}", "{LAST_APP}", "{LAST_APP}"):
        raise RuntimeError("Unrecognized stock power-on rules")
    for key in ("remoteKey", "localKey", "micomPower", "lastPowerOn"):
        reasons[key] = APP
    return {"profile": {"defaultApps": default, "idleApp": idle}, "rules": rules}

def owned(path, value):
    return path.is_file() and not path.is_symlink() and read(path) == value

def present(path):
    return path.exists() or path.is_symlink()

def remove_owned(path, value):
    if present(path):
        if not owned(path, value):
            raise RuntimeError("Refusing to remove modified " + str(path))
        path.unlink()

def installed():
    if not APPINFO.is_file() or not (D / "tvlauncher").is_file():
        return False
    info = luna(AM + "getAppInfo", {"id": APP, "properties": ["id", "appCategory"]})
    item = info.get("appInfo", info)
    return item.get("id") == APP and "home" in item.get("appCategory", [])

def safe_installation():
    # Only secure root-executed paths. Do not touch media accounts or cache contents.
    for path in [D, D / "tvlauncher", D / "native-home.py", D / "native-home-guard.sh",
                 D / "lib", D / "takeover.sh", D / "takeover-legacy.sh", D / "boot.sh",
                 D / "debloat.sh", D / "hbr"]:
        if not path.exists():
            continue
        if path.is_symlink() or path.stat().st_uid != 0:
            raise RuntimeError("Not a root-owned path: " + str(path))
        path.chmod(path.stat().st_mode & 0o777 & ~0o022)
        if path.name in ("lib", "hbr") and path.is_dir():
            for f in path.iterdir():
                if f.is_symlink():
                    if f.resolve().parent != path.resolve():
                        raise RuntimeError("External library symlink: " + str(f))
                    continue
                if not f.is_file() or f.stat().st_uid != 0:
                    raise RuntimeError("Unexpected library/support file: " + str(f))
                f.chmod(f.stat().st_mode & 0o777 & ~0o022)

def guard_link(restart=False):
    if D == RUNTIME:
        target = D / "native-home-guard.sh"
        if present(RUNTIME_GUARD):
            if not RUNTIME_GUARD.is_symlink() or Path(os.readlink(str(RUNTIME_GUARD))) != target:
                raise RuntimeError("Foreign runtime guard hook")
        else:
            RUNTIME_GUARD.parent.mkdir(parents=True, exist_ok=True)
            RUNTIME_GUARD.symlink_to(target)
        # The old guard was active only while Home was enabled. Retire its hook
        # and exact root-owned Python process when upgrading from v0.1.7.
        if GUARD.is_symlink() and Path(os.readlink(str(GUARD))) in (target, LEGACY_GUARD):
            GUARD.unlink()
        for proc in Path("/proc").iterdir():
            if not proc.name.isdigit():
                continue
            try:
                if proc.stat().st_uid != 0:
                    continue
                args = (proc / "cmdline").read_bytes().split(b"\0")
                if len(args) == 4 and args[-1] == b"" and (
                        Path(os.fsdecode(args[0])).name == "python3" and
                        ((args[2] == b"guard" and
                          os.fsdecode(args[1]) in (str(D / "native-home.py"), str(DATA / "native-home.py"))) or
                         (restart and args[2] == b"watch" and
                          os.fsdecode(args[1]) == str(D / "native-home.py")))):
                    os.kill(int(proc.name), signal.SIGTERM)
            except (OSError, ValueError):
                continue
        return
    if GUARD.is_symlink() and GUARD.resolve() == D / "native-home-guard.sh":
        return
    if GUARD.is_symlink() and Path(os.readlink(str(GUARD))) == LEGACY_GUARD:
        # Only migrate our known legacy hook, never overwrite another integration.
        GUARD.unlink()
    if present(GUARD):
        raise RuntimeError("Foreign native Home guard hook")
    GUARD.parent.mkdir(parents=True, exist_ok=True)
    GUARD.symlink_to(D / "native-home-guard.sh")

def disable(show=False):
    if not ENABLED.exists():
        print("Native Home is off")
        return
    cfg = read(ENABLED)
    for path, key in [(RULES, "rules"), (PROFILE, "profile")]:
        if present(path) and not owned(path, cfg[key]):
            raise RuntimeError("Configuration changed externally: " + str(path))
    remove_owned(RULES, cfg["rules"])
    remove_owned(PROFILE, cfg["profile"])
    rescan()
    select(LG)
    if not verify(LG):
        raise RuntimeError("Stock Home profile not restored; state retained for retry")
    # Keep recovery state until LG Home has actually accepted the launch.
    if show:
        launch(LG)
    ENABLED.unlink()
    if GUARD.is_symlink() and GUARD.resolve() == D / "native-home-guard.sh":
        GUARD.unlink()
    os.sync()
    print("Native Home disabled; stock boot rules restored")

def enable(adopt=False):
    if ENABLED.exists():
        print("Native Home already enabled")
        return
    if Path("/tmp/tvlauncher-home").exists() or Path("/tmp/tvlauncher-home25-owned").exists():
        raise RuntimeError("Deactivate bind-mount takeover first")
    if not installed():
        raise RuntimeError("Install the native Home IPK first")
    cfg = desired(profiles())
    if adopt:
        if not verify(APP) or not owned(PROFILE, cfg["profile"]) or not owned(RULES, cfg["rules"]):
            raise RuntimeError("Existing experimental configuration does not match; nothing adopted")
    else:
        if not verify(LG):
            raise RuntimeError("Home/idle profiles are not stock; use adopt for the tested configuration")
        if any(present(path) for path in (RULES, PROFILE)):
            raise RuntimeError("Existing boot/profile override; refusing to overwrite")
    safe_installation()
    guard_link()
    # Do not follow a symlink in the legacy data tree when creating the boot inhibit marker.
    fd = os.open(str(NOBOOT.parent), os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        marker = os.open(NOBOOT.name, os.O_WRONLY | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK,
                         0o644, dir_fd=fd)
        os.close(marker)
    finally:
        os.close(fd)
    write(ENABLED, cfg)
    try:
        if not adopt:
            write(PROFILE, cfg["profile"])
            rescan()
            select(APP)
            if not verify(APP):
                raise RuntimeError("Native Home profile verification failed")
            write(RULES, cfg["rules"])
        os.sync()
    except Exception:
        disable()
        raise
    subprocess.run(["sh", str(D / "native-home-guard.sh")], check=False)
    print("Native Home enabled" + (" (adopted test configuration)" if adopt else ""))

@contextlib.contextmanager
def locked():
    STATE.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (STATE / "lock").open("a") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        yield

def guard():
    failures = 0
    while ENABLED.exists():
        time.sleep(15)
        with locked():
            if not ENABLED.exists():
                return
            try:
                cfg = read(ENABLED)
                if not owned(RULES, cfg["rules"]) or not owned(PROFILE, cfg["profile"]):
                    print("Native Home files changed; guard stopped, manual repair required", flush=True)
                    return
                ok = installed()
                failures = 0 if ok else failures + 1
                if ok:
                    if not verify(APP):
                        rescan()
                    record = luna("luna://com.webos.settingsservice/getSystemSettings",
                                  {"category": "general", "keys": ["defaultApps"]})
                    if record.get("settings", {}).get("defaultApps", {}).get("home") != APP:
                        select(APP)
                if failures >= 3:
                    disable(show=True)
                    return
            except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
                print("Guard check:", exc, flush=True)
                if not APPINFO.exists() or not (D / "tvlauncher").exists():
                    failures += 1
                    if failures >= 3:
                        disable(show=True)
                        return

def package_missing():
    # A missing application partition is not an uninstall. An appinfo that
    # still exists (even during an upgrade) also prevents destructive cleanup.
    return APPINFO.parent.parent.is_dir() and not present(APPINFO)

def cleanup_runtime():
    if D != RUNTIME:
        raise RuntimeError("Refusing to remove a non-IPK runtime")
    for path in (D.parent, D):
        st = path.lstat()
        if not stat.S_ISDIR(st.st_mode) or st.st_uid != 0 or st.st_mode & 0o022:
            raise RuntimeError("Unsafe runtime cleanup path: " + str(path))
    subprocess.run(["sh", str(D / "takeover.sh"), "unprepare"],
                   cwd=str(D), timeout=25, check=True)
    # Only the dedicated, protected runtime is removed. Never touch DATA,
    # its NOBOOT marker, the backup or the legacy playback role.
    shutil.rmtree(str(D))
    if RUNTIME_GUARD.is_symlink() and Path(os.readlink(str(RUNTIME_GUARD))) == D / "native-home-guard.sh":
        RUNTIME_GUARD.unlink()
    os.sync()
    print("Uninstalled IPK runtime; user data preserved", flush=True)

def uninstall():
    # Restore Home even if SAM has not stopped the jailed entry yet.
    # Release the state lock before attempting the supervisor lock.
    with locked():
        if not package_missing():
            return False
        luna(AM + "getAppInfo", {"id": LG, "properties": ["id"]})
        if ENABLED.exists():
            disable(show=True)
    # Same lock ordering as the supervisor (supervisor, then Home state).
    # Do not remove files from under a running launcher or deploy operation.
    with SUPERVISOR_LOCK.open("a") as f:
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return False
        with locked():
            if not package_missing():
                return False
            # If a concurrent launch re-enabled Home, retry from the start.
            if ENABLED.exists():
                return False
            cleanup_runtime()
            return True

def watch_step(missing_since, check_home=True):
    if package_missing():
        now = time.monotonic()
        if missing_since is None:
            missing_since = now
        if now - missing_since >= UNINSTALL_GRACE:
            return missing_since, uninstall()
        return missing_since, False
    if not present(APPINFO):
        # Application storage is not ready; reset the absence timer.
        return None, False
    if not check_home:
        return None, False
    with locked():
        if ENABLED.exists():
            cfg = read(ENABLED)
            if any(present(path) and not owned(path, cfg[key])
                   for path, key in ((RULES, "rules"), (PROFILE, "profile"))):
                raise RuntimeError("Native Home files changed; manual repair required")
            if not present(RULES) or not present(PROFILE):
                # An interrupted rollback must finish rather than reselect APP.
                disable(show=True)
            elif installed():
                if not verify(APP):
                    rescan()
                record = luna("luna://com.webos.settingsservice/getSystemSettings",
                              {"category": "general", "keys": ["defaultApps"]})
                if record.get("settings", {}).get("defaultApps", {}).get("home") != APP:
                    select(APP)
    return None, False

def watch():
    missing_since = None
    next_home_check = 0
    while True:
        time.sleep(POLL_INTERVAL)
        try:
            # Cheap filesystem checks only on most wakeups; avoid periodic
            # LS2 process launches and service traffic during playback.
            if not package_missing():
                missing_since = None
            now = time.monotonic()
            check_home = now >= next_home_check
            if check_home:
                next_home_check = now + HOME_CHECK_INTERVAL
            missing_since, done = watch_step(missing_since, check_home)
            if done:
                return
        except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as exc:
            # In particular, a temporary LS2 failure during rollback must
            # not kill the only process capable of restoring LG Home.
            print("Runtime guard:", exc, flush=True)

def self_uninstall():
    # Invoked in a separate session: survives the native entry and its
    # supervisor being terminated by SAM when switching Home or removing APP.
    # Do not ask the installer to remove anything until stock Home is restored.
    if D != RUNTIME:
        raise RuntimeError("Self-uninstall requires the IPK runtime")
    if ENABLED.exists():
        disable(show=True)
    else:
        launch(LG)
    luna("luna://com.webos.appInstallService/remove", {"id": APP})
    print("Self-uninstall requested after launching LG Home", flush=True)

def crash():
    if not ENABLED.exists():
        return
    now = time.monotonic()
    try:
        times = [t for t in read(CRASHES) if 0 <= now - t <= 60]
    except (OSError, ValueError):
        times = []
    times.append(now)
    write(CRASHES, times)
    if len(times) >= 3:
        print("Repeated native Home failures; restoring LG Home")
        disable(show=True)

def main():
    if os.geteuid() != 0:
        raise RuntimeError("Root required")
    action = sys.argv[1]
    if action == "guard":
        guard()
        return
    if action == "watch":
        if D != RUNTIME:
            raise RuntimeError("Runtime guard requires the IPK runtime")
        watch()
        return
    with locked():
        if action in ("on", "adopt"):
            enable(action == "adopt")
        elif action == "off":
            disable()
        elif action in ("repair-hook", "restart-hook"):
            if D == RUNTIME or ENABLED.exists():
                guard_link(restart=action == "restart-hook")
                subprocess.run(["sh", str(D / "native-home-guard.sh"),
                                "restart" if action == "restart-hook" else ""], check=True)
        elif action == "self-uninstall":
            # Keep diagnostics outside the app directory and independent of
            # the calling process, which may disappear as LG Home launches.
            with (STATE / "self-uninstall.log").open("a") as log, \
                    contextlib.redirect_stdout(log), contextlib.redirect_stderr(log):
                try:
                    self_uninstall()
                except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
                    print("Self-uninstall refused:", exc, flush=True)
                    sys.exit(1)
        elif action == "stock":
            launch(LG)
        elif action == "toggle-stock":
            current = luna(AM + "getForegroundAppInfo", {}).get("appId")
            launch(LG if current == APP else APP)
        elif action == "crash":
            crash()
        elif action == "status":
            print("Native Home: " + ("on" if ENABLED.exists() else "off"))
        else:
            raise RuntimeError("Usage: native-home.py on|off|adopt|status|stock|toggle-stock|guard|crash")

if __name__ == "__main__":
    try:
        main()
    except (IndexError, OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
        print("native Home:", exc, file=sys.stderr)
        sys.exit(1)
