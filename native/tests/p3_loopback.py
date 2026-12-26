"""Start a test-only, unprivileged loopback SSH service and run the native tests.
All keys, configuration, local and remote files are disposable. No system
sshd configuration, user trust store, or account keys are read or modified.
"""
import os
import pathlib
import pwd
import socket
import subprocess
import tempfile
import time


def main():
    if os.geteuid() == 0:
        raise SystemExit("Run as a normal test user")
    with tempfile.TemporaryDirectory(prefix="aura-test-", dir=pathlib.Path.cwd() / "native" / "target") as tmp:
        root = pathlib.Path(tmp)
        for key in ("host", "client"):
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(root / key)], check=True)
        pin = subprocess.check_output(["ssh-keygen", "-lf", str(root / "host.pub")], text=True).split()[1]
        user = pwd.getpwuid(os.getuid()).pw_name
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        config = root / "sshd_config"
        config.write_text(f"""ListenAddress 127.0.0.1
Port {port}
HostKey {tmp}/host
AuthorizedKeysFile {tmp}/client.pub
PidFile {tmp}/pid
AllowUsers {user}
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
PermitRootLogin no
AllowAgentForwarding no
PermitUserRC no
GatewayPorts no
PermitOpen 127.0.0.1:*
PermitListen 127.0.0.1:*
Subsystem sftp internal-sftp
""")
        proc = subprocess.Popen(["/usr/sbin/sshd", "-D", "-e", "-f", str(config)])
        try:
            time.sleep(0.5)
            if proc.poll() is not None:
                raise RuntimeError("Test SSH service exited")
            env = dict(os.environ, AURA_P3_FIXTURE=tmp, AURA_P3_PORT=str(port),
                       AURA_P3_USER=user, AURA_P3_PIN=pin)
            subprocess.run(["cargo", "test", "--manifest-path", "native/Cargo.toml",
                            "--all-features", "--locked", "--test", "p3", "--",
                            "--ignored", "isolated_openssh", "--nocapture"],
                           env=env, check=True, timeout=180)
        finally:
            proc.terminate()
            proc.wait(timeout=5)


if __name__ == "__main__":
    main()
