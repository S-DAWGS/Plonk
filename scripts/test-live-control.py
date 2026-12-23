"""Exercise an isolated development build without touching the user's workspace."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time


def check(binary):
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="plonk-") as folder:
        endpoint = str(Path(folder) / "live.sock")
        env = dict(os.environ, HOME=folder, PLONK_SOCKET=endpoint)
        app = subprocess.Popen([str(Path(binary).resolve())], env=env, cwd=folder)
        try:
            for _ in range(300):
                if app.poll() is not None:
                    raise RuntimeError(f"early exit: {app.returncode}")
                if Path(endpoint).is_socket():
                    break
                time.sleep(0.1)
            assert Path(endpoint).stat().st_mode & 0o777 == 0o600

            def request(i, op, count, **fields):
                with socket.socket(socket.AF_UNIX) as client:
                    client.settimeout(10)
                    client.connect(endpoint)
                    payload = dict(id=str(i), op=op, **fields)
                    client.sendall(json.dumps(payload).encode() + b"\n")
                    line = client.makefile("rb").readline(65537)
                    assert line.endswith(b"\n") and len(line) <= 65536
                    reply = json.loads(line)
                    print(op, reply, flush=True)
                    assert reply["id"] == str(i)
                    if count is None:
                        assert reply["ok"] is False and reply["error"]
                    else:
                        assert reply["ok"] is True and reply["result"]["body_count"] == count

            request(1, "inspect", 0)
            request(2, "add_box", None, origin=[0, 0, 0], size=[0, 20, 30])
            request(3, "inspect", 0)
            request(4, "add_box", 1, origin=[0, 0, 0], size=[10, 20, 30])
            request(5, "inspect", 1)
            request(6, "undo", 0)
            request(7, "inspect", 0)
        finally:
            app.terminate()
            app.wait(timeout=10)


if __name__ == "__main__":
    check(sys.argv[1])
