"""Rehearse signed installs on only disposable data and isolated install roots."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from packages import APP, NAME, ROOT, digest, output, run, target


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def rejected(operation):
    try:
        operation()
    except (ValueError, subprocess.CalledProcessError):
        return
    raise RuntimeError("Invalid input was accepted")


def install(folder, release, root, step):
    package = folder / release["installer"]
    if target() == "windows-x64":
        app = root / "install/auraterm-native.exe"
        args = [package, "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/NOICONS",
                "/PREVIEWDRILL=1", "/DIR=" + str(app.parent), "/LOG=" + str(root / (step + ".log"))]
        if step == "rollback":
            rejected(lambda: run(*args))
            args.append("/PREVIEWROLLBACK=1")
        run(*args)
        require((app.parent / "preview.version").read_text() == release["version"], "Wrong installed version")
    elif target() == "linux-x64":
        # Redirect both dpkg's database and filesystem. Dependencies come
        # from the host and are checked by actually launching the binary.
        prefix = root / "install"
        admin = prefix / "var/lib/dpkg"
        admin.mkdir(parents=True, exist_ok=True)
        (admin / "status").touch()
        with (root / (step + ".log")).open("w") as log:
            run("fakeroot", "dpkg", "--root=" + str(prefix), "--force-depends", "--install", package,
                stderr=log)
        app = prefix / "usr/bin" / NAME
        require(output("dpkg-query", "--admindir=" + str(admin), "-W", "-f=" + "$" + "{Version}", NAME)
                == release["version"], "Wrong Debian version")
        require("not found" not in output("ldd", app), "Unsatisfied runtime dependency")
    else:
        mount = root / "mount"
        mount.mkdir(exist_ok=True)
        run("hdiutil", "attach", package, "-readonly", "-nobrowse", "-mountpoint", mount)
        bundle = root / (APP + ".app")
        try:
            if bundle.exists():
                bundle.rename(root / ("previous-" + step + ".app"))
            run("ditto", mount / bundle.name, bundle)
            run("codesign", "--verify", "--strict", bundle)
        finally:
            run("hdiutil", "detach", mount)
        app = bundle / "Contents/MacOS/auraterm-native"
    require(digest(app) == release["binarySha256"], "Installed executable mismatch")
    flag = "--p3-smoke" if step == "upgrade" else "--window-smoke"
    result = output(app, flag)
    require(("AURATERM_P3_SMOKE" if step == "upgrade" else "AURATERM_WINDOW_SMOKE") in result,
            "No window smoke marker")
    print(step, result, flush=True)
    return app


def data_drill(app, root):
    def data(*args):
        return output(app, "--preview-data", *args)
    old = root / "stable copy"
    old.mkdir()
    for name in ("settings.json", "connections.json"):
        sample = json.loads((ROOT / "native/tests/fixtures" / name).read_bytes())
        if name == "settings.json":
            sample.update(futureProperty={"path": "日志/α"}, autoShareToCloud=True,
                          inputHistory=["SYNTHETIC_FORBIDDEN"], masterPasswordHash="SYNTHETIC_FORBIDDEN")
        else:
            sample[0]["password"] = "SYNTHETIC_FORBIDDEN"
        (old / name).write_text(json.dumps(sample), encoding="utf-8")
    before = {f.name: digest(f) for f in old.iterdir()}
    new = root / "native copy"
    data("plan", old)
    require(not new.exists(), "Preflight wrote a profile")
    pending = root / ".aura-pending-interrupted"
    pending.mkdir()
    (pending / "settings.json").write_text("{}")
    rejected(lambda: data("verify", pending))
    data("import", old, new)
    rejected(lambda: data("import", old, new))
    data("verify", new / "before")
    data("verify", new)
    workspace = new / "workspace.json"
    require(all(b"SYNTHETIC_FORBIDDEN" not in p.read_bytes() for p in new.rglob("*.json")),
            "Unsafe fields in copy")
    document = json.loads(workspace.read_bytes())
    document["settings"]["fontSize"] = 21
    document["connections"][0]["name"] = "实验室"
    workspace.write_text(json.dumps(document), encoding="utf-8")
    data("backup", workspace, root / "rescue")
    data("restore", root / "rescue", root / "preserved")
    require(json.loads((root / "preserved/workspace.json").read_bytes()) == document,
            "Backup did not preserve preview changes")
    export = root / "export"
    data("export", workspace, export)
    data("verify", export)
    data("import", export, root / "reloaded")
    require(json.loads((root / "reloaded/workspace.json").read_bytes()) == document,
            "Legacy round trip changed data")
    rollback = root / "restored"
    data("restore", new / "before", rollback)
    restored = json.loads((rollback / "settings.json").read_bytes())
    require(restored["fontSize"] == 16 and restored["futureProperty"]["path"] == "日志/α"
            and restored["workspaceState"]["focusedPaneId"] == "east"
            and not restored["autoShareToCloud"], "Recovery lost metadata or enabled sharing")
    require(before == {f.name: digest(f) for f in old.iterdir()}, "Source changed")
    if os.name != "nt":
        require(all(p.stat().st_mode & 0o077 == 0 for p in new.rglob("*.json")), "Excessive permissions")
    (export / "settings.json").write_text("{}")
    rejected(lambda: data("restore", export, root / "corrupt"))
    require(not (root / "corrupt").exists(), "Invalid restore published")
    print("CHECK preflight, import, backup, restore, export, stable readers, permissions and corruption", flush=True)
    return workspace


def rehearse(old, current, out, previous, key, version, sign, verify, public):
    require(digest(old) != digest(current), "Use distinct old and new builds")
    out.mkdir(parents=True, exist_ok=False)
    trust = out / "local-test-public.pem"
    public(key, trust)
    first, second = out / previous, out / version
    sign(old, previous, first, key, True)
    sign(current, version, second, key, True)
    rejected(lambda: verify(second, trust))
    rejected(lambda: verify(first, trust, internal=True, installed=version))
    with tempfile.TemporaryDirectory(prefix="aura-p4-drill-") as temp:
        root = Path(temp)
        # Validate artifacts again immediately before each install.
        a = verify(first, trust, internal=True)
        install(first, a, root, "install")
        b = verify(second, trust, internal=True, installed=previous)
        tampered = root / "tampered"
        shutil.copytree(second, tampered)
        with (tampered / b["installer"]).open("ab") as f:
            f.write(b"!")
        rejected(lambda: verify(tampered, trust, internal=True))
        b = verify(second, trust, internal=True, installed=previous)
        app = install(second, b, root, "upgrade")
        workspace = data_drill(app, root)
        saved = digest(workspace)
        a = verify(first, trust, internal=True, installed=version, rollback=True)
        install(first, a, root, "rollback")
        require(digest(workspace) == saved, "Rollback touched user data")
    report = dict(platform=target(), sequence=[previous, version, previous],
                  internal=True, install=True, upgrade=True, rollback=True, migration=True,
                  signedManifest=True, tamperRejected=True, smoke=True, switchDefault=False)
    (out / "drill.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report))
