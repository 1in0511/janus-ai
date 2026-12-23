"""python3 -m unittest discover -s script"""
import hashlib
import http.server
import io
import os
import platform
import shutil
import subprocess
import tarfile
import tempfile
import threading
import time
import unittest
import zipfile
from pathlib import Path

from package_desktop import DESKTOP_ID, INSTALL_SH

FOLDER = Path(__file__).resolve().parent
SYSTEM = platform.system()
ARCH = {"AMD64": "x86_64"}.get(platform.machine(), platform.machine())


def program(version):
    return f"#!/bin/sh\necho janus {version}\n"


def linux_build(version):
    """What `package_linux_portable` makes, with a program that only says its version."""
    files = {
        "janus": program(version),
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


def macos_build(version):
    """What `package_macos` makes: a disk image with the app."""
    with tempfile.TemporaryDirectory() as folder:
        volume = Path(folder) / "volume"
        executable = volume / "Janus.app/Contents/MacOS/Janus"
        executable.parent.mkdir(parents=True)
        executable.write_text(program(version))
        executable.chmod(0o755)
        image = Path(folder) / "Janus.dmg"
        for attempt in range(5):
            made = subprocess.run(["hdiutil", "create", "-quiet", "-volname", "Janus",
                                   "-srcfolder", volume, "-ov", image])
            if made.returncode == 0:
                return image.read_bytes()
            time.sleep(2 * attempt)
        raise RuntimeError("hdiutil could not make a disk image")


def windows_build(version):
    """What `package_windows_portable` makes."""
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as archive:
        archive.writestr(f"Janus-{version}-windows-x86_64/janus.exe", program(version))
        archive.writestr(f"Janus-{version}-windows-x86_64/doc/LICENSE", "")
    return out.getvalue()


ENDING, BUILD = {
    ("Linux", "x86_64"): ("linux-x86_64.tar.gz", linux_build),
    ("Darwin", "arm64"): ("macos-arm64.dmg", macos_build),
    ("Darwin", "x86_64"): ("macos-x86_64.dmg", macos_build),
    ("Windows", "x86_64"): ("windows-x86_64.zip", windows_build),
}.get((SYSTEM, ARCH), (None, None))
OLD, NEW = "1.9.0", "1.10.0"


@unittest.skipUnless(BUILD, "there is no build of Janus for this system")
class Install(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.builds = {version: BUILD(version) for version in (OLD, NEW)}

    def setUp(self):
        pages = self.pages = {f"/tag/v{NEW}": b""}
        for version, data in self.builds.items():
            name = f"Janus-{version}-{ENDING}"
            pages[f"/download/v{version}/{name}"] = data
            sums = f"{'0' * 64}  Janus-{version}-other.deb\n{hashlib.sha256(data).hexdigest()}  {name}\n"
            pages[f"/download/v{version}/SHA256SUMS"] = sums.encode()

        class Releases(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                if self.path == "/latest":
                    self.send_response(302)
                    self.send_header("Location", f"/tag/v{NEW}")
                    self.send_header("Content-Length", "0")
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
        self.home = Path(home.name).resolve()
        self.temporary = self.home / "temporary"
        self.temporary.mkdir()

    def run_with(self, command, text, variables):
        environment = {**os.environ, "JANUS_RELEASES": self.address, "HOME": str(self.home),
                       "TMPDIR": str(self.temporary), "TEMP": str(self.temporary),
                       "TMP": str(self.temporary), "LOCALAPPDATA": str(self.home), **variables}
        for name in {"PREFIX", "JANUS_VERSION"} - set(variables):
            environment.pop(name, None)
        done = subprocess.run(command, input=text, env=environment, capture_output=True, timeout=300)
        # Nothing it downloaded stays behind.
        self.assertEqual([path.name for path in self.temporary.iterdir()], [])
        return done.returncode, (done.stdout + done.stderr).decode(errors="replace")


@unittest.skipIf(SYSTEM == "Windows", "install.ps1 is for Windows")
class Shell(Install):
    """install.sh on Linux and macOS, piped into the shell as the README has it."""

    def install(self, **variables):
        if SYSTEM == "Darwin":
            # Not the folder everyone shares.
            variables.setdefault("PREFIX", str(self.home / "Applications"))
        return self.run_with(["sh"], (FOLDER / "install.sh").read_bytes(), variables)

    def installed(self, prefix=None):
        if SYSTEM == "Darwin":
            path = self.home / (prefix or "Applications") / "Janus.app/Contents/MacOS/Janus"
        else:
            path = self.home / (prefix or ".local") / "bin/janus"
        return subprocess.check_output([path], text=True) if path.exists() else None

    def test_the_latest_release_is_installed_for_the_user(self):
        code, said = self.install()
        self.assertEqual(code, 0, said)
        self.assertEqual(self.installed(), f"janus {NEW}\n")

    @unittest.skipUnless(SYSTEM == "Linux", "what an app menu and a PATH need")
    def test_the_app_menu_and_the_path_are_looked_after(self):
        code, said = self.install()
        self.assertEqual(code, 0, said)
        self.assertTrue((self.home / f".local/share/applications/{DESKTOP_ID}.desktop").exists())
        self.assertIn("add ", said)
        code, said = self.install(PATH=f"{os.environ['PATH']}:{self.home}/.local/bin")
        self.assertEqual(code, 0, said)
        self.assertNotIn("add ", said)

    def test_a_version_and_a_place_can_be_chosen(self):
        place = {"PREFIX": str(self.home / "else where")}
        code, said = self.install(JANUS_VERSION=f"v{OLD}", **place)
        self.assertEqual(code, 0, said)
        self.assertEqual(self.installed("else where"), f"janus {OLD}\n")
        self.assertIsNone(self.installed())
        # A later one takes its place.
        code, said = self.install(**place)
        self.assertEqual(code, 0, said)
        self.assertEqual(self.installed("else where"), f"janus {NEW}\n")

    def test_a_damaged_download_is_not_installed(self):
        name = f"/download/v{NEW}/Janus-{NEW}-{ENDING}"
        self.pages[name] = self.pages[name][:-1]
        code, said = self.install()
        self.assertEqual(code, 1)
        self.assertIn("Nothing was installed", said)
        self.assertIsNone(self.installed())

    def test_a_file_the_checksums_do_not_name_is_not_installed(self):
        self.pages[f"/download/v{NEW}/SHA256SUMS"] = b""
        self.assertEqual(self.install()[0], 1)
        self.assertIsNone(self.installed())

    def test_a_release_without_checksums_says_so(self):
        del self.pages[f"/download/v{NEW}/SHA256SUMS"]
        code, said = self.install()
        self.assertEqual(code, 0, said)
        self.assertIn("not checked", said)

    def test_what_is_missing_is_named(self):
        code, said = self.install(JANUS_VERSION="7.0")
        self.assertEqual(code, 1)
        self.assertIn(f"Version 7.0 has no Janus-7.0-{ENDING}", said)
        self.assertIn(self.address, said)


@unittest.skipUnless(SYSTEM == "Windows", "install.ps1 is for Windows")
class PowerShell(Install):
    """install.ps1 in Windows' own PowerShell, and in the newer one where it is installed."""

    def setUp(self):
        super().setUp()
        self.shortcut = Path(os.environ["APPDATA"], "Microsoft/Windows/Start Menu/Programs/Janus.lnk")
        if self.shortcut.exists():
            self.skipTest("Janus is installed here")
        self.addCleanup(lambda: self.shortcut.unlink(missing_ok=True))
        self.folder = self.home / "Programs/Janus"

    def shells(self):
        return [name for name in ("powershell", "pwsh") if shutil.which(name)]

    def install(self, shell, **variables):
        command = f"Get-Content -Raw -LiteralPath '{FOLDER / 'install.ps1'}' | Invoke-Expression"
        return self.run_with([shell, "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", command],
                             None, variables)

    def installed(self):
        path = self.folder / "janus.exe"
        return path.read_text() if path.exists() else None

    def test_a_later_release_takes_the_place_of_an_earlier_one(self):
        for shell in self.shells():
            for version, variables in ((OLD, {"JANUS_VERSION": OLD}), (NEW, {})):
                with self.subTest(shell=shell, version=version):
                    code, said = self.install(shell, **variables)
                    self.assertEqual(code, 0, said)
                    self.assertEqual(self.installed(), program(version))
                    self.assertTrue((self.folder / "doc/LICENSE").exists())
                    self.assertTrue(self.shortcut.exists())
                    self.assertEqual([p.name for p in self.folder.parent.iterdir()], ["Janus"])

    def test_what_the_checksums_do_not_confirm_is_not_installed(self):
        name = f"/download/v{NEW}/Janus-{NEW}-{ENDING}"
        self.pages[name] = self.pages[name][:-1]
        for shell in self.shells():
            with self.subTest(shell=shell):
                code, said = self.install(shell)
                self.assertNotEqual(code, 0)
                # The console breaks its lines anywhere.
                self.assertIn("Nothingwasinstalled", "".join(said.split()))
                self.assertIsNone(self.installed())

    def test_what_is_missing_is_named(self):
        for shell in self.shells():
            with self.subTest(shell=shell):
                code, said = self.install(shell, JANUS_VERSION="7.0")
                self.assertNotEqual(code, 0)
                self.assertIn("Version7.0hasno", "".join(said.split()))


del Install  # Only what builds on it is a test.


if __name__ == "__main__":
    unittest.main()
