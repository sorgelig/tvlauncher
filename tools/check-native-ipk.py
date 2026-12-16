#!/usr/bin/env python3
"""Check the actual release IPK, not merely the bridge-only test package."""
import io
import json
from pathlib import Path
import sys
import tarfile

ipk = Path(sys.argv[1])
expected = json.loads((Path(__file__).resolve().parent.parent / "native-home/appinfo.json").read_text())
assert ipk.name == f"{expected['id']}_{expected['version']}_arm.ipk", ipk.name
raw = ipk.read_bytes()
assert raw.startswith(b"!<arch>\n")
members = {}
i = 8
while i < len(raw):
    header = raw[i:i+60]
    assert header[58:60] == b"\x60\n"
    name = header[:16].decode().strip().rstrip("/")
    size = int(header[48:58])
    members[name] = raw[i+60:i+60+size]
    i += 60 + size + size % 2
assert set(members) == {"debian-binary", "control.tar.gz", "data.tar.gz"}
with tarfile.open(fileobj=io.BytesIO(members["control.tar.gz"])) as t:
    control = t.extractfile("./control").read().decode().splitlines()
    assert f"Package: {expected['id']}" in control
    assert f"Version: {expected['version']}" in control
    assert "Architecture: arm" in control
prefix = "./usr/palm/applications/" + expected["id"] + "/"
with tarfile.open(fileobj=io.BytesIO(members["data.tar.gz"])) as t:
    names = set(t.getnames())
    def get(name):
        return t.extractfile(prefix + name).read()
    info = json.loads(get("appinfo.json"))
    assert info["id"] == expected["id"]
    assert info["version"] == expected["version"]
    for name in ["native-probe", "payload/tvlauncher"]:
        data = get(name)
        assert data[:4] == b"\x7fELF" and data[4] == 1 and data[18:20] == b"\x28\x00"
        assert t.getmember(prefix + name).mode & 0o111
    for name in ["takeover.sh", "takeover-legacy.sh", "boot.sh", "debloat.sh", "native-home.py",
                 "native-home-guard.sh", "LICENSE", "THIRD-PARTY-NOTICES.md"]:
        assert prefix + "payload/" + name in names, name
    for lib in ["avformat-plx.so.63", "avcodec-plx.so.63", "avutil-plx.so.61", "swresample-plx.so.7"]:
        assert prefix + "payload/lib/lib" + lib in names, lib
    assert prefix + "payload/lib/libass-plx.so.0" in names
    assert not any(n.startswith(prefix + "payload/hbr/") or "earc_route-" in n for n in names)
    assert all(t.getmember(n).isfile() for n in names)
print("Self-contained native IPK validated:", len(raw), "bytes")
