"""Run on a dedicated X11 display with a window manager and xdotool, from repo root."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time


def drive(binary, home, args, edit):
    env = dict(os.environ, HOME=home, XDG_CONFIG_HOME=home, SHELL="/bin/sh")
    file = Path(home, "auraterm-native-preview", "workspace.json")
    app = subprocess.Popen([binary, *args], env=env)
    try:
        def x(*cmd):
            return subprocess.check_output(["xdotool", *cmd], timeout=10, text=True).strip()
        window = x("search", "--sync", "--onlyvisible", "--name", "Native Preview").splitlines()[0]
        x("windowactivate", "--sync", window)
        time.sleep(1)
        if edit:
            # 1100 x 720 logical pixels, scale 1. Swap local and SSH then
            # drag the outside vertical divider from 37% to 50%.
            for a,b,c,d in [("95","88","750","250"),("407","370","550","370")]:
                x("mousemove","--window",window,a,b,"mousedown","1","sleep","0.2",
                  "mousemove","--window",window,c,d,"sleep","0.25","mouseup","1")
                time.sleep(0.35)
        stamp = file.stat().st_mtime_ns if file.exists() else None
        x("key", "ctrl+shift+s")
        for _ in range(40):
            if file.exists() and file.stat().st_mtime_ns != stamp:
                break
            time.sleep(0.1)
        else:
            raise RuntimeError("Workspace save did not complete")
        state = json.loads(file.read_text())["settings"]["workspaceState"]
        root = state["paneLayout"]
        assert root["first"]["tabId"] == "s" and root["second"]["first"]["tabId"] == "l", root
        assert abs(root["ratio"] - 0.5) < 0.01 and state["activeTabId"] == "l", state
        assert len(state["nativeGroups"]) == 2 and len(state["tabs"]) == 4
        if not edit:
            with socket.socket() as listener:
                listener.settimeout(6)
                listener.bind(("127.0.0.1",0))
                listener.listen()
                x("key","ctrl+shift+n")
                time.sleep(0.3)
                x("type","--delay","35",f"tcp 127.0.0.1 {listener.getsockname()[1]}")
                x("key","Return")
                for attempt in range(2):
                    if attempt:
                        x("key","ctrl+shift+r")
                    peer,_=listener.accept()
                    with peer:
                        peer.settimeout(5)
                        time.sleep(0.3)
                        peer.sendall(b"Connected\r\n")
                        x("type","--delay","50","ping")
                        received=peer.recv(4,socket.MSG_WAITALL)
                        assert received==b"ping",received
                        x("key","ctrl+shift+x")
                        assert peer.recv(1)==b""
                        time.sleep(0.3)
                print("CHECK TCP prompt, typing, disconnect and reconnect OK")
        x("windowactivate","--sync",window)
        x("key","alt+F4")
        if app.wait(timeout=8) != 0:
            raise RuntimeError("Window manager close failed")
        print("CHECK", "import+drag" if edit else "restart", "save, focus, hidden tab and WM close OK")
    finally:
        if app.poll() is None:
            app.kill()
            app.wait()


if __name__ == "__main__":
    if os.environ.get("AURA_ISOLATED_X11") != "1":
        sys.exit("Use only on a dedicated Xvfb display. Set AURA_ISOLATED_X11=1.")
    exe = sys.argv[1]
    with tempfile.TemporaryDirectory() as home:
        drive(exe, home, ["--import", "native/tests/fixtures/settings.json",
                          "native/tests/fixtures/connections.json"], True)
        drive(exe, home, [], False)
