"""Deploy the authenticated package payload, without touching user data.

The program and manifest are embedded in the native entry's supervisor command.
Never import or execute a script directly from the jailed application directory.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile

DEST = Path("/var/lib/webosbrew/tvlauncher-runtime")
DATA = Path("/media/developer/tvlauncher")
SOURCE = Path("/media/developer/apps/usr/palm/applications/org.sorgelig.tvlauncher.home/payload")
ROLE = Path("/var/luna-service2/roles.d/tvlauncher-runtime.role.json")
LS_MANIFEST = Path("/var/luna-service2/manifests.d/tvlauncher-runtime.json")
MARKER = ".ipk-payload.json"
TOP = {"tvlauncher", "takeover.sh", "takeover-legacy.sh", "boot.sh", "debloat.sh",
       "native-home.py", "native-home-guard.sh", "LICENSE", "THIRD-PARTY-NOTICES.md"}
REQUIRED = TOP

def allowed(name):
    parts = name.split("/")
    if len(parts) == 1:
        return name in TOP
    return (len(parts) == 2 and parts[0] == "lib"
            and parts[1] not in ("", ".", "..") and not parts[1].startswith("."))

def secure_dir(path):
    path.mkdir(mode=0o755, exist_ok=True)
    st = path.lstat()
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != 0:
        raise RuntimeError("Not a root-owned directory: " + str(path))
    path.chmod(stat.S_IMODE(st.st_mode) & ~0o022)

def trusted_file(path, entry):
    try:
        st = path.lstat()
        return (stat.S_ISREG(st.st_mode) and st.st_uid == 0
                and stat.S_IMODE(st.st_mode) == entry["mode"]
                and st.st_size == entry["size"])
    except FileNotFoundError:
        return False

def trusted_marker(path):
    try:
        st = path.lstat()
        if not stat.S_ISREG(st.st_mode) or st.st_uid != 0 or st.st_mode & 0o022:
            return None
        return json.loads(path.read_text())
    except (OSError, ValueError):
        return None

def sync_dir(path):
    fd = os.open(str(path), os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)

def copy_checked(src, dst, entry):
    # O_NOFOLLOW prevents an app-controlled symlink from exposing arbitrary root-readable files.
    fd = os.open(str(src), os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as inp, dst.open("xb") as out:
        st = os.fstat(inp.fileno())
        if not stat.S_ISREG(st.st_mode) or st.st_size != entry["size"]:
            raise RuntimeError("Invalid packaged file: " + str(src))
        digest = hashlib.sha256()
        remaining = entry["size"]
        while remaining:
            buf = inp.read(min(1024 * 1024, remaining))
            if not buf:
                raise RuntimeError("Truncated payload: " + str(src))
            remaining -= len(buf)
            digest.update(buf)
            out.write(buf)
        if inp.read(1) or digest.hexdigest() != entry["sha256"]:
            raise RuntimeError("Payload checksum mismatch: " + str(src))
        out.flush()
        os.fchmod(out.fileno(), entry["mode"])
        os.fsync(out.fileno())

def prepare():
    subprocess.run(["/bin/sh", str(DEST / "takeover.sh"), "prepare"],
                   cwd=str(DEST), timeout=25, check=True)

def deploy(manifest):
    files = manifest["files"]
    if not REQUIRED.issubset(files) or not any(n.startswith("lib/") for n in files):
        raise RuntimeError("Incomplete payload")
    if any(not allowed(n) or v["mode"] not in (0o644, 0o755) for n, v in files.items()):
        raise RuntimeError("Unexpected payload filename or permissions")
    # The install parent must not let unprivileged processes rename our root directory.
    parent = DEST.parent.lstat()
    if not stat.S_ISDIR(parent.st_mode) or parent.st_uid != 0 or parent.st_mode & 0o022:
        raise RuntimeError("Unsafe installation parent: " + str(DEST.parent))
    secure_dir(DEST)
    # Data stays on the larger application partition; never execute code from it.
    secure_dir(DATA)
    secure_dir(DEST / "lib")
    marker = DEST / MARKER
    if trusted_marker(marker) == manifest and all(
            trusted_file(DEST / n, v) for n, v in files.items()):
        if not ROLE.is_file() or not LS_MANIFEST.is_file():
            prepare()
        subprocess.run(["python3", str(DEST / "native-home.py"), "repair-hook"],
                       cwd=str(DEST), timeout=25, check=True)
        print("IPK payload already installed", flush=True)
        return False
    print("Deploying IPK payload " + manifest["version"], flush=True)
    # Verify every file before publishing any of them. Staging is private, on the same filesystem.
    stage = Path(tempfile.mkdtemp(prefix=".ipk-stage-", dir=str(DEST)))
    try:
        for name, entry in files.items():
            target = stage / name
            target.parent.mkdir(parents=True, exist_ok=True)
            copy_checked(SOURCE / name, target, entry)
            old = DEST / name
            if old.is_dir() and not old.is_symlink():
                raise RuntimeError("Unexpected directory at managed file: " + str(old))
        # No marker means a power interruption is retried on the next launch.
        if marker.exists() or marker.is_symlink():
            marker.unlink()
        sync_dir(DEST)
        # The executable is published last. No process is launched until the whole set is ready.
        for name in sorted(files, key=lambda n: (n == "tvlauncher", n)):
            os.replace(str(stage / name), str(DEST / name))
        # Retire the old bundled installer and source archives, not a separately installed module.
        old_hbr = DEST / "hbr"
        if old_hbr.is_symlink():
            old_hbr.unlink()
        elif old_hbr.is_dir():
            shutil.rmtree(old_hbr)
        for old in DEST.glob("earc_route-*-source.tar.gz"):
            if old.is_file() or old.is_symlink():
                old.unlink()
        sync_dir(DEST / "lib")
        sync_dir(DEST)
        prepare()
        # Restart an existing watcher so it loads the newly deployed code.
        subprocess.run(["python3", str(DEST / "native-home.py"), "restart-hook"],
                       cwd=str(DEST), timeout=25, check=True)
        record = stage / "marker"
        with record.open("x") as f:
            json.dump(manifest, f, sort_keys=True)
            f.flush()
            os.fchmod(f.fileno(), 0o600)
            os.fsync(f.fileno())
        os.replace(str(record), str(marker))
        sync_dir(DEST)
        print("IPK payload installed successfully", flush=True)
        return True
    finally:
        shutil.rmtree(str(stage))

if __name__ == "__main__":
    try:
        if os.geteuid() != 0:
            raise RuntimeError("Root-enabled Homebrew Channel required")
        deploy(json.loads(sys.argv[1]))
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as exc:
        print("IPK deployment failed:", exc, file=sys.stderr, flush=True)
        sys.exit(1)
