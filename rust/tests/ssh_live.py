"""Drive a real GPUI window against a loopback-only, read-only SFTP fixture.

Requires the debug ui-driver build, a graphical desktop and Paramiko (test only).
The one-time password is generated in memory and never passed via argv or env.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import logging
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import threading
import time

import paramiko

REMOTE = "/results/中文 任务/output.xml"
START = (
    '<robot schemaversion="4"><suite name="Remote"><test name="Check"><kw name="Poll">'
)
END = '<status status="FAIL"/></kw><status status="FAIL"/></test><status status="FAIL"/></suite></robot>'


class Fixture:
    def __init__(self, path):
        self.path = path
        self.listed = []
        self.opened = []
        self.directory = path.is_dir()
        self.key = paramiko.ECDSAKey.generate()
        self.secret = secrets.token_urlsafe(20)
        self.logins = 0
        self.reads = []
        self.forbidden = []
        self.connections = []
        self.sock = socket.socket()
        self.sock.bind(("127.0.0.1", 0))
        self.port = self.sock.getsockname()[1]
        self.sock.listen()
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        class Server(paramiko.ServerInterface):
            def check_auth_password(_, username, password):
                self.logins += 1
                if username == "robot" and password == self.secret:
                    return paramiko.AUTH_SUCCESSFUL
                return paramiko.AUTH_FAILED

            def get_allowed_auths(_, username):
                return "password"

            def check_channel_request(_, kind, chanid):
                if kind == "session":
                    return paramiko.OPEN_SUCCEEDED
                self.forbidden.append(kind)
                return paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED

            def check_channel_exec_request(_, channel, command):
                self.forbidden.append("exec")
                return False

        class Handle(paramiko.SFTPHandle):
            def read(handle, offset, length):
                data = super().read(offset, length)
                if isinstance(data, bytes):
                    self.reads.append((offset, len(data)))
                return data

        def source(path):
            if not self.directory:
                return self.path if path == REMOTE else None
            if not path.startswith("/") or "\\" in path or ".." in path.split("/"):
                self.forbidden.append(path)
                return None
            candidate = self.path / path.lstrip("/")
            if not candidate.resolve().is_relative_to(self.path.resolve()):
                self.forbidden.append(path)
                return None
            return candidate

        class Files(paramiko.SFTPServerInterface):
            def canonicalize(_, path):
                return "/home/robot" if path == "." else path

            def list_folder(_, path):
                obj = source(path)
                self.listed.append(path)
                if not self.directory or not obj or obj.name == "restricted":
                    return paramiko.SFTP_PERMISSION_DENIED
                if not obj.is_dir():
                    return paramiko.SFTP_NO_SUCH_FILE
                return [
                    paramiko.SFTPAttributes.from_stat(f.lstat(), f.name)
                    for f in obj.iterdir()
                ]

            def stat(_, path):
                obj = source(path)
                if not obj:
                    return paramiko.SFTP_PERMISSION_DENIED
                try:
                    return paramiko.SFTPAttributes.from_stat(obj.lstat())
                except FileNotFoundError:
                    return paramiko.SFTP_NO_SUCH_FILE

            lstat = stat

            def open(_, path, flags, attr):
                obj = source(path)
                if not obj or flags & (
                    os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_TRUNC
                ):
                    self.forbidden.append("write or wrong path")
                    return paramiko.SFTP_PERMISSION_DENIED
                self.opened.append(path)
                if self.directory and obj.name == "private.xml":
                    return paramiko.SFTP_PERMISSION_DENIED
                handle = Handle(flags)
                try:
                    handle.readfile = obj.open("rb")
                except FileNotFoundError:
                    return paramiko.SFTP_NO_SUCH_FILE
                return handle

        while True:
            try:
                conn, _ = self.sock.accept()
            except OSError:
                return
            transport = paramiko.Transport(conn)
            self.connections.append(transport)
            transport.add_server_key(self.key)
            transport.set_subsystem_handler("sftp", paramiko.SFTPServer, Files)
            transport.start_server(event=threading.Event(), server=Server())

    def close(self):
        self.sock.close()
        for session in self.connections:
            session.close()


def run(exe, shots, folder, directories=False):
    root = folder / "files"
    if directories:
        home = root / "home/robot"
        reports = home / "测试 结果"
        child = reports / "A" / "1"
        child.mkdir(parents=True)
        (reports / "restricted").mkdir()
        (reports / "manual.xml").write_text(
            '<robot><suite name="Manual"><test name="selected file">', encoding="utf-8"
        )
        (reports / "notes.txt").write_text("not shown")
        (home / "other").mkdir()
        (child / "output.xml").write_text(
            '<robot><suite name="First"><test name="initial task">', encoding="utf-8"
        )
        if os.name != "nt":
            (child / "loop").symlink_to(reports, target_is_directory=True)
    fixture = Fixture(root if directories else folder / "source.xml")
    local = folder / "local.xml"
    local.write_text('<robot><suite name="Local">', encoding="utf-8")
    app = subprocess.Popen(
        [str(exe.resolve()), "--watch", str(local)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        env=dict(os.environ, GPUI_KIT_DRIVER="stdin", GPUI_KIT_DRIVER_SIZE="1060x690"),
    )

    def send(command):
        app.stdin.write(command + "\n")
        app.stdin.flush()
        line = app.stdout.readline()
        assert line, "GPUI driver stopped"
        result = json.loads(line)
        assert result["ok"], command.split()[0]
        return result

    def shot(name):
        if shots:
            send("wait 160")
            send(f'screenshot "{shots / (name + ".png")}"')

    def wait_for(name, predicate, timeout=15):
        start = time.monotonic()
        while not predicate():
            if time.monotonic() - start >= timeout:
                shot("failure")
                raise AssertionError(
                    f"Timeout: {name}, password checks: {fixture.logins}"
                )
            send("wait 120")
        print("ok", name, flush=True)

    def exists(name):
        return send("find id:" + name)["count"] == 1

    def rows(term):
        return [v for v in send("find role:treeitem")["elements"] if term in v["label"]]

    def fill(name, text):
        send("click id:ssh-" + name)
        send("key " + ("cmd-a" if os.name != "nt" else "ctrl-a"))
        send("type " + text)

    try:
        wait_for("local source", lambda: rows("Local"))
        send("click id:live-ssh")
        send("wait 180")
        fill("host", "127.0.0.1")
        fill("port", str(fixture.port))
        fill("user", "robot")
        if not directories:
            fill("path", REMOTE)
        fill("password", fixture.secret)
        shot("login")
        send("click id:ssh-connect")
        wait_for("fingerprint prompt", lambda: exists("ssh-trust"))
        assert fixture.logins == 0
        send("click id:ssh-reject")
        wait_for("cancel before authentication", lambda: exists("ssh-login"))
        assert fixture.logins == 0
        send("click id:ssh-login")
        send("wait 180")
        fill("password", fixture.secret)
        send("click id:ssh-connect")
        wait_for("new confirmation after cancel", lambda: exists("ssh-trust"))
        assert fixture.logins == 0
        print(
            "Expected SHA256:"
            + base64.b64encode(hashlib.sha256(fixture.key.asbytes()).digest())
            .decode()
            .rstrip("=")
        )
        shot("verify")
        send("click id:ssh-trust")
        wait_for("authenticated", lambda: fixture.logins == 1)
        send("wait 500")
        if directories:

            def items():
                return [
                    v["label"]
                    for v in send("find role:listitem")["elements"]
                    if v["visible"]
                ]

            def tabs():
                return [v["label"] for v in send("find role:tab")["elements"]]

            def click(name):
                send("click id:" + name)
                send("wait 150")

            wait_for("home directory", lambda: items() == ["other", "测试 结果"])
            assert not fixture.opened
            click("ssh-entry-0")
            wait_for(
                "empty directory selectable",
                lambda: not items()
                and not send("find id:ssh-watch-here")["elements"][0]["disabled"],
            )
            click("ssh-home")
            wait_for("home navigation", lambda: items() == ["other", "测试 结果"])
            click("ssh-entry-1")
            wait_for(
                "only directories and XML",
                lambda: items() == ["A", "restricted", "manual.xml"],
            )
            shot("browse")
            click("ssh-entry-1")
            wait_for(
                "permission denied",
                lambda: send("find id:ssh-watch-here")["elements"][0]["disabled"]
                is True,
            )
            shot("denied")
            click("ssh-up")
            wait_for("parent directory", lambda: "manual.xml" in items())
            (reports / "private.xml").write_text("<robot/>")
            click("ssh-refresh")
            wait_for("refresh directory", lambda: "private.xml" in items())
            click("ssh-entry-3")
            wait_for(
                "file permission failure leaves browsing available",
                lambda: any(p.endswith("private.xml") for p in fixture.opened)
                and exists("ssh-browse")
                and not exists("ssh-login"),
            )
            click("ssh-browse")
            wait_for("browse from unreadable file", lambda: "manual.xml" in items())
            click("ssh-watch-entry-2")
            wait_for("explicit non-output XML", lambda: rows("selected file"))
            assert fixture.logins == 1
            click("remove-run-" + str(tabs().index("private.xml")))
            click("ssh-browse")
            wait_for("browse again", lambda: "restricted" in items())
            click("ssh-watch-here")
            wait_for(
                "nested output automatically discovered", lambda: "First" in tabs()
            )
            assert items() == ["A/1/output.xml"]
            shot("folder")
            (reports / "restricted").rmdir()
            new = reports / "B" / "sub" / "job"
            new.mkdir(parents=True)
            (new / "ignore.xml").write_text("<robot/>")
            if os.name != "nt":
                linked = reports / "link"
                linked.mkdir()
                (linked / "output.xml").symlink_to(child / "output.xml")
            (new / "OUTPUT.XML").write_text(
                '<robot><suite name="New"><test name="new task">', encoding="utf-8"
            )
            wait_for("new nested output", lambda: "New" in tabs())
            assert items() == ["A/1/output.xml", "B/sub/job/OUTPUT.XML"]
            assert not any("loop" in path for path in fixture.listed)
            assert not any(
                "ignore.xml" in path or "/link/" in path for path in fixture.opened
            )
            assert not fixture.forbidden and fixture.logins == 1
            shot("discovery")
            click("ssh-result-0")
            wait_for("first child", lambda: rows("initial task"))
            with (child / "output.xml").open("a", encoding="utf-8") as f:
                f.write('<msg level="INFO">growing</msg>')
            wait_for("child incremental read", lambda: rows("growing"))
            fixture.connections[-1].close()
            with (child / "output.xml").open("a", encoding="utf-8") as f:
                f.write('<msg level="INFO">after resume</msg>')
            wait_for("directory reconnect", lambda: len(rows("after resume")) == 1)
            assert len(rows("growing")) == 1 and fixture.logins == 2
            click("live-run-" + str(tabs().index("New")))
            wait_for(
                "second child", lambda: rows("new task") and not rows("initial task")
            )
            click("ssh-browse")
            wait_for("child folder", lambda: "OUTPUT.XML" in items())
            fill("address", "/home/robot/测试 结果")
            send("key enter")
            wait_for("absolute navigation", lambda: "manual.xml" in items())
            click("ssh-watch-entry-0")
            wait_for("overlapping directory", lambda: "A" in tabs())

            def next_scan():
                path = "/home/robot/测试 结果/A/1"
                before = fixture.listed.count(path)
                wait_for("next scan", lambda: fixture.listed.count(path) > before)
                send("wait 400")

            next_scan()
            assert tabs().count("First") == 1
            click("remove-run-" + str(tabs().index("A")))
            wait_for(
                "still covered by ancestor",
                lambda: "A" not in tabs() and "First" in tabs(),
            )
            click("remove-run-" + str(tabs().index("First")))
            next_scan()
            assert "First" not in tabs()
            click("live-run-" + str(tabs().index("New")))
            click("ssh-stop")
            wait_for(
                "shared disconnect",
                lambda: exists("ssh-login") and not fixture.connections[-1].is_active(),
            )
            click("ssh-login")
            fill("password", fixture.secret)
            click("ssh-connect")
            wait_for(
                "login via discovered child",
                lambda: fixture.logins == 3 and exists("ssh-browse"),
            )
            next_scan()
            assert "First" not in tabs()
            click("remove-run-" + str(tabs().index("测试 结果")))
            wait_for(
                "remove folder preserves manual and local",
                lambda: set(tabs()) == {"Local", "Manual"},
            )
            click("live-run-" + str(tabs().index("Manual")))
            click("ssh-browse")
            wait_for("browse after directory removal", lambda: "manual.xml" in items())
            click("ssh-home")
            wait_for("return home", lambda: items() == ["other", "测试 结果"])
            listed = fixture.listed.count("/home/robot/other")
            click("ssh-watch-entry-0")
            wait_for(
                "watch empty directory",
                lambda: "other" in tabs()
                and fixture.listed.count("/home/robot/other") > listed
                and not items(),
            )
            (home / "other/output.xml").write_text(
                '<robot><suite name="At root"><test name="job">', encoding="utf-8"
            )
            wait_for(
                "new output directly inside watched directory",
                lambda: "At root" in tabs() and items() == ["output.xml"],
            )
            click("remove-run-" + str(tabs().index("other")))
            wait_for(
                "remove empty-directory subscription",
                lambda: set(tabs()) == {"Local", "Manual"},
            )
            assert fixture.logins == 3 and not fixture.forbidden
            click("remove-run-" + str(tabs().index("Manual")))
            wait_for(
                "last subscription closes session",
                lambda: not fixture.connections[-1].is_active(),
            )
            return
        shot("waiting")
        data = (
            START + '<msg level="INFO">' + "x" * 600000 + '</msg><msg level="INFO">初始'
        )
        fixture.path.write_text(data, encoding="utf-8")
        wait_for("initial backfill", lambda: rows("Poll"))
        assert not rows("初始")
        data += "消息</msg>"
        with fixture.path.open("a", encoding="utf-8") as output:
            output.write("消息</msg>")
        wait_for("split message", lambda: rows("初始消息"))
        shot("stream")
        send("click id:live-follow")
        send("wait 200")
        fixture.connections[-1].close()
        before = len(fixture.reads)
        data += '<msg level="FAIL">after reconnect</msg>' + END
        with fixture.path.open("a", encoding="utf-8") as output:
            output.write('<msg level="FAIL">after reconnect</msg>' + END)
        wait_for("resumed without replay", lambda: rows("after reconnect"))
        assert fixture.logins == 2
        assert sum(n for _, n in fixture.reads[before:]) < 65000
        assert len(rows("初始消息")) == 1
        assert fixture.path.read_text(encoding="utf-8") == data
        shot("complete")
        send("key " + ("cmd-f" if os.name != "nt" else "ctrl-f"))
        send("type after reconnect")
        wait_for(
            "remote search",
            lambda: exists("hit-next")
            and rows("after reconnect")
            and not rows("初始消息"),
        )
        send("key escape")
        wait_for("full context", lambda: rows("初始消息"))
        fixture.path.write_text(
            '<robot><suite name="Replacement"><test name="Second">', encoding="utf-8"
        )
        wait_for("replacement", lambda: rows("Second") and not rows("Poll"))
        send("click id:ssh-stop")
        wait_for(
            "disconnect",
            lambda: exists("ssh-login") and not fixture.connections[-1].is_active(),
        )
        assert rows("Second")
        send("click id:ssh-login")
        send("wait 200")
        fill("password", "invalid")
        send("click id:ssh-connect")
        wait_for(
            "rejected password", lambda: fixture.logins == 3 and exists("ssh-login")
        )
        send("wait 1800")
        assert fixture.logins == 3
        shot("rejected")
        fixture.key = paramiko.ECDSAKey.generate()
        send("click id:ssh-login")
        send("wait 200")
        fill("password", fixture.secret)
        send("click id:ssh-connect")
        wait_for("key rotation blocked before password", lambda: exists("ssh-forget"))
        assert fixture.logins == 3
        shot("changed")
        assert rows("Second"), "a failed re-login must not destroy the cached tree"
        send("click id:ssh-forget")
        send("wait 160")
        send("click id:clear-pin")
        wait_for(
            "new credentials required after forgetting a key",
            lambda: exists("ssh-login"),
        )
        assert fixture.logins == 3
        send("click id:ssh-login")
        send("wait 160")
        fill("password", fixture.secret)
        send("click id:ssh-connect")
        wait_for("new key requires explicit trust", lambda: exists("ssh-trust"))
        assert fixture.logins == 3
        send("click id:ssh-trust")
        wait_for(
            "re-authenticated",
            lambda: fixture.logins == 4 and exists("ssh-stop") and rows("Second"),
        )
        send("click id:remove-run-1")
        wait_for("local session retained", lambda: rows("Local"))
        assert not fixture.forbidden
    finally:
        if app.poll() is None:
            send("quit")
        fixture.close()
        assert app.wait(timeout=10) == 0


if __name__ == "__main__":
    logging.getLogger("paramiko").setLevel(logging.CRITICAL)
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    parser.add_argument("--screenshots", type=Path)
    parser.add_argument("--directories", action="store_true")
    args = parser.parse_args()
    if args.screenshots:
        args.screenshots.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as directory:
        run(args.executable, args.screenshots, Path(directory), args.directories)
