#!/usr/bin/env python3
"""Build the webOS shortcut or self-installing native IPK."""
import io
import hashlib
import json
import pathlib
import struct
import shlex
import subprocess
import tempfile
import sys
import tarfile
import zlib

native = "--native" in sys.argv
root = pathlib.Path(__file__).resolve().parent.parent / ("native-home" if native else "standalone")
info = json.loads((root / "appinfo.json").read_text())
app_id = info["id"]


def icon(n):
    # Dark blue tile, cyan screen and white play symbol, no external assets.
    def rgb(x, y):
        x, y = x / n, y / n
        if 0.13 <= x <= 0.87 and 0.20 <= y <= 0.71:
            if x < 0.17 or x > 0.83 or y < 0.24 or y > 0.67:
                return (81, 208, 231)
            if 0.39 <= x <= 0.64 and abs(y - 0.455) <= (0.64 - x) * 0.65:
                return (240, 249, 255)
        if 0.38 <= x <= 0.62 and 0.76 <= y <= 0.80:
            return (81, 208, 231)
        return (21, 38, 59)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    pixels = b"".join(b"\0" + bytes(c for x in range(n) for c in rgb(x, y)) for y in range(n))
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 2, 0, 0, 0)) + chunk(
        b"IDAT", zlib.compress(pixels, 9)
    ) + chunk(b"IEND", b"")


def archive(entries):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz", format=tarfile.USTAR_FORMAT) as tf:
        for path, data, mode in entries:
            entry = tarfile.TarInfo(path)
            entry.size = len(data)
            entry.mode = mode
            tf.addfile(entry, io.BytesIO(data))
    return stream.getvalue()


prefix = "./usr/palm/applications/" + app_id + "/"
payload = None
if "--payload" in sys.argv:
    if not native:
        raise SystemExit("--payload requires --native")
    payload = pathlib.Path(sys.argv[sys.argv.index("--payload") + 1])
    if not payload.is_dir():
        raise SystemExit("Payload directory is missing")
    names = ["tvlauncher", "takeover.sh", "takeover-legacy.sh", "boot.sh",
             "debloat.sh", "native-home.py", "native-home-guard.sh", "LICENSE",
             "THIRD-PARTY-NOTICES.md"]
    paths = [payload / n for n in names]
    for folder in ("lib", "hbr"):
        paths.extend(sorted((payload / folder).iterdir()))
    paths.extend(sorted(payload.glob("earc_route-*-source.tar.gz")))
    if not any(p.parent.name == "lib" for p in paths) or not any(p.parent.name == "hbr" for p in paths):
        raise SystemExit("Missing player or receiver support libraries")
    payload_entries = []
    manifest = {"version": info["version"], "files": {}}
    for path in paths:
        name = path.relative_to(payload).as_posix()
        data = path.read_bytes()
        mode = 0o755 if name == "tvlauncher" or name.endswith(".sh") else 0o644
        payload_entries.append((prefix + "payload/" + name, data, mode))
        manifest["files"][name] = {"mode": mode, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    deploy_command = ("python3 -c " + shlex.quote((root / "deploy.py").read_text())
                      + " " + shlex.quote(json.dumps(manifest, sort_keys=True, separators=(",", ":"))))
if native:
    supervisor = (root / "supervisor.sh").read_text()
    supervisor = supervisor.replace("@DEPLOY@", deploy_command if payload is not None else ":")
    command = (
        'umask 022; session=$(mktemp -d /tmp/tvlauncher-native-session.XXXXXX) || exit 1; '
        'chmod 755 "$session" || exit 1; setsid /bin/sh -c ' + shlex.quote(supervisor) +
        ' tvlauncher-native-supervisor @OWNER@ @START@ "$session" </dev/null >"$session/supervisor.log" 2>&1 & '
        'printf "session=%s\\n" "$session"'
    )
    body = shlex.quote(json.dumps({"command": command}, separators=(",", ":")))
    with tempfile.TemporaryDirectory() as tmp:
        tmp = pathlib.Path(tmp)
        (tmp / "probe.sh").write_text((root / "probe-template.sh").read_text().replace("@BODY@", body))
        subprocess.run(["clang", "--target=armv7a-linux-gnueabihf", "-nostdlib", "-static",
                        "-fuse-ld=lld", "-Wl,-e,_start", "-Wl,--build-id=none",
                        str(root / "entry.S"), "-o", "native-probe"], cwd=tmp, check=True)
        entries = [(prefix + "native-probe", (tmp / "native-probe").read_bytes(), 0o755)]
    entries.append((prefix + "appinfo.json", (root / "appinfo.json").read_bytes(), 0o644))
    if payload is not None:
        entries.extend(payload_entries)
else:
    entries = [(prefix + name, (root / name).read_bytes(), 0o755 if name.endswith(".sh") else 0o644)
               for name in ("appinfo.json", "index.html", "launch.sh")]
entries += [(prefix + "icon80.png", icon(80), 0o644), (prefix + "icon130.png", icon(130), 0o644)]
control = (
    f"Package: {app_id}\nVersion: {info['version']}\nSection: misc\nPriority: optional\n"
    f"Architecture: {'arm' if native else 'all'}\nMaintainer: tvlauncher\nDescription: tvlauncher\n"
    f"Webos-Package-Format-Version: 2\nWebos-Packager-Info: {json.dumps({'app': app_id})}\n"
).encode()
members = [
    ("debian-binary", b"2.0\n"),
    ("control.tar.gz", archive([("./control", control, 0o644)])),
    ("data.tar.gz", archive(entries)),
]
out = pathlib.Path(sys.argv[1])
out.parent.mkdir(parents=True, exist_ok=True)
with out.open("wb") as fp:
    fp.write(b"!<arch>\n")
    for name, content in members:
        header = f"{name:<16}{0:<12}{0:<6}{0:<6}{'100644':<8}{len(content):<10}\x60\n".encode()
        assert len(header) == 60
        fp.write(header)
        fp.write(content)
        if len(content) % 2:
            fp.write(b"\n")
print(out)
