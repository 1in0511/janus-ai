"""python3 -m unittest discover -s script"""
import hashlib
import http.server
import io
import platform
import subprocess
import tarfile
import tempfile
import threading
import unittest
from pathlib import Path

from package_desktop import DESKTOP_ID, INSTALL_SH

SCRIPT = Path(__file__).with_name("install.sh")


def tarball(version):
    """What `package_linux_portable` makes, with a program that only says its version."""
    files = {
        "janus": f"#!/bin/sh\necho janus {version}\n",
        "janus.svg": "<svg/>",
        "janus.png": "",
        f"{DESKTOP_ID}.desktop": "[Desktop Entry]\nExec=janus\n",
        "install.sh": INSTALL_SH.replace("@DESKTOP_ID@", DESKTOP_ID),
    }
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w:gz") as archive:
        for name, text in files.items():
            info = tarfile.TarInfo(f"Janus-{version}-linux-x86_64/{name}")
            info.size, info.mode = len(text.encode()), 0o755
            archive.addfile(info, io.BytesIO(text.encode()))
    return out.getvalue()


@unittest.skipUnless((platform.system(), platform.machine()) == ("Linux", "x86_64"), "installs the Linux build")
class Install(unittest.TestCase):
    def setUp(self):
        pages = self.pages = {"/tag/v1.10.0": b""}
        for version in ("1.9.0", "1.10.0"):
            name = f"Janus-{version}-linux-x86_64.tar.gz"
            data = pages[f"/download/v{version}/{name}"] = tarball(version)
            sums = f"{'0' * 64}  Janus-{version}-linux-x86_64.deb\n{hashlib.sha256(data).hexdigest()}  {name}\n"
            pages[f"/download/v{version}/SHA256SUMS"] = sums.encode()

        class Releases(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path == "/latest":
                    self.send_response(302)
                    self.send_header("Location", "/tag/v1.10.0")
                    self.end_headers()
                    return
                page = pages.get(self.path)
                self.send_response(404 if page is None else 200)
                self.send_header("Content-Length", str(len(page or b"")))
                self.end_headers()
                if self.command == "GET":
                    self.wfile.write(page or b"")

            do_HEAD = do_GET

            def log_message(self, *_):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Releases)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.address = f"http://127.0.0.1:{server.server_port}"
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name)

    def install(self, **variables):
        # Piped into the shell, as the README has it.
        environment = {"PATH": "/usr/bin:/bin", "HOME": str(self.home), "TMPDIR": str(self.home),
                       "JANUS_RELEASES": self.address, **variables}
        done = subprocess.run(["sh"], input=SCRIPT.read_bytes(), env=environment, capture_output=True)
        # Nothing it downloaded stays behind.
        self.assertEqual([path.name for path in self.home.glob("tmp*")], [])
        return done.returncode, done.stderr.decode()

    def installed(self, prefix=".local"):
        program = self.home / prefix / "bin/janus"
        return subprocess.check_output([program], text=True) if program.exists() else None

    def test_the_latest_release_is_installed_for_the_user(self):
        code, said = self.install()
        self.assertEqual(code, 0, said)
        self.assertEqual(self.installed(), "janus 1.10.0\n")
        self.assertTrue((self.home / f".local/share/applications/{DESKTOP_ID}.desktop").exists())
        self.assertIn("add ", said)
        # Once more, over the first, with the folder on the path.
        code, said = self.install(PATH=f"/usr/bin:/bin:{self.home}/.local/bin")
        self.assertEqual(code, 0, said)
        self.assertNotIn("add ", said)

    def test_a_version_and_a_place_can_be_chosen(self):
        code, said = self.install(JANUS_VERSION="v1.9.0", PREFIX=str(self.home / "else where"))
        self.assertEqual(code, 0, said)
        self.assertEqual(self.installed("else where"), "janus 1.9.0\n")
        self.assertIsNone(self.installed())

    def test_a_damaged_download_is_not_installed(self):
        name = "/download/v1.10.0/Janus-1.10.0-linux-x86_64.tar.gz"
        self.pages[name] = self.pages[name][:-1]
        code, said = self.install()
        self.assertEqual(code, 1)
        self.assertIn("Nothing was installed", said)
        self.assertIsNone(self.installed())

    def test_a_file_the_checksums_do_not_name_is_not_installed(self):
        self.pages["/download/v1.10.0/SHA256SUMS"] = b""
        self.assertEqual(self.install()[0], 1)
        self.assertIsNone(self.installed())

    def test_a_release_without_checksums_says_so(self):
        del self.pages["/download/v1.10.0/SHA256SUMS"]
        code, said = self.install()
        self.assertEqual(code, 0, said)
        self.assertIn("not checked", said)

    def test_what_is_missing_is_named(self):
        code, said = self.install(JANUS_VERSION="7.0")
        self.assertEqual(code, 1)
        self.assertIn("Version 7.0 has no Janus-7.0-linux-x86_64.tar.gz", said)
        self.assertIn(self.address, said)


if __name__ == "__main__":
    unittest.main()
