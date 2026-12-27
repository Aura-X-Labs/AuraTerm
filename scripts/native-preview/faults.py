"""Inject a write error and a hard process interruption on Linux, using only fixtures."""
from pathlib import Path
import resource
import shutil
import signal
import subprocess
import sys
import tempfile

from packages import ROOT, digest, run


def check(executable, root):
    source = root / "old"
    source.mkdir()
    for name in ("settings.json", "connections.json"):
        shutil.copyfile(ROOT / "native/tests/fixtures" / name, source / name)
    snapshot = {p.name: digest(p) for p in source.iterdir()}
    for interrupt in (False, True):
        def limit():
            # Only the disposable child process receives these limits.
            resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
            resource.setrlimit(resource.RLIMIT_FSIZE, (64, 64))
            signal.signal(signal.SIGXFSZ, signal.SIG_DFL if interrupt else signal.SIG_IGN)

        destination = root / ("interrupted" if interrupt else "failed")
        cmd = [executable, "--preview-data", "import", source, destination]
        process = subprocess.run(cmd, cwd=root, capture_output=True, timeout=20, preexec_fn=limit)
        if interrupt:
            if process.returncode != -signal.SIGXFSZ or not list(root.glob(".aura-pending-*")):
                raise RuntimeError("Expected abrupt termination during staging")
        elif process.returncode == 0 or b"os error 27" not in process.stderr:
            raise RuntimeError("Expected a file size limit error during staging")
        if destination.exists() or snapshot != {p.name: digest(p) for p in source.iterdir()}:
            raise RuntimeError("Partial destination or modified source")
        run(*cmd, cwd=root)
        run(executable, "--preview-data", "verify", destination / "before")
        run(executable, "--preview-data", "verify", destination)
        print("Recovered after", "SIGXFSZ" if interrupt else "EFBIG")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="aura-write-test-") as tmp:
        check(Path(sys.argv[1]).resolve(strict=True), Path(tmp))
