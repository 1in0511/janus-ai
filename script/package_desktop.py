import argparse
import base64
import contextlib
import datetime
import json
import os
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DESKTOP_ID = "local.janus.desktop"
MAINTAINER = "huey1in <204129337+1in0511@users.noreply.github.com>"
# Signs the time of each Windows signature, so it stays valid after the certificate expires.
WINDOWS_TIMESTAMP_URL = "http://timestamp.digicert.com"
# Installs the portable Linux build for the current user, or removes it with --uninstall.
INSTALL_SH = """#!/bin/sh
# Install Janus for this user: the program in ~/.local/bin, its icon and its entry in
# the app menu. Run ./install.sh --uninstall to remove them. PREFIX picks another place.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
prefix=${PREFIX:-$HOME/.local}
entry="$prefix/share/applications/@DESKTOP_ID@.desktop"
files="$prefix/bin/janus $prefix/share/icons/hicolor/scalable/apps/janus.svg $prefix/share/icons/hicolor/256x256/apps/janus.png $entry"
if [ "${1:-}" = "--uninstall" ]; then
    rm -f $files
    echo "Removed Janus from $prefix. Its data stays in ${XDG_DATA_HOME:-$HOME/.local/share}/janus."
    exit 0
fi
install -Dm755 "$here/janus" "$prefix/bin/janus"
install -Dm644 "$here/janus.svg" "$prefix/share/icons/hicolor/scalable/apps/janus.svg"
install -Dm644 "$here/janus.png" "$prefix/share/icons/hicolor/256x256/apps/janus.png"
mkdir -p "$prefix/share/applications"
sed "s|^Exec=.*|Exec=$prefix/bin/janus|" "$here/@DESKTOP_ID@.desktop" > "$entry"
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$prefix/share/applications" || true
fi
echo "Installed Janus to $prefix/bin/janus; it is in the app menu as Janus."
command -v bwrap >/dev/null 2>&1 || echo "Workspace commands need Bubblewrap: install the bubblewrap package."
command -v zenity >/dev/null 2>&1 || echo 'Messages such as "Janus is already running", and folder pickers on a desktop without a portal, need zenity: install the zenity package.'
missing=$(ldd "$here/janus" 2>/dev/null | awk '/not found/ {print $1}' | tr '\\n' ' ')
if [ -n "$missing" ]; then
    echo "Janus will not start until these libraries are installed: $missing"
    echo "They come with GTK 3 and WebKitGTK 4.1: libgtk-3-0 and libwebkit2gtk-4.1-0 on Debian and Ubuntu, gtk3 and webkit2gtk4.1 on Fedora, gtk3 and webkit2gtk-4.1 on Arch, gtk3 and libwebkit2gtk-4_1-0 on openSUSE."
fi
"""


def copy_licenses(destination, license_name="LICENSE"):
    destination.mkdir(parents=True, exist_ok=True)
    shutil.copy2(ROOT / "LICENSE", destination / license_name)
    shutil.copy2(ROOT / "NOTICE", destination)
    shutil.copytree(ROOT / "assets/licenses", destination / "licenses")
    # The licenses of every crate built into the binary, for the platform packaged here.
    subprocess.run(
        [sys.executable, str(ROOT / "script/third_party_licenses.py"),
         str(destination / "licenses/THIRD-PARTY-LICENSES.txt")],
        check=True,
    )


def run_with_secret(command, failure):
    """Runs a command that has a password among its arguments. A failure ends packaging
    with this message instead of a traceback that would print the arguments."""
    if subprocess.run(command).returncode != 0:
        sys.exit(failure)


def notary_credentials(identity):
    """The Apple ID arguments for notarytool when APPLE_ID, APPLE_TEAM_ID and
    APPLE_APP_PASSWORD (an app-specific password) are all set, else None. Variables
    that are set but empty count as unset: a missing Actions secret reads as empty."""
    names = ("APPLE_ID", "APPLE_TEAM_ID", "APPLE_APP_PASSWORD")
    values = [os.environ.get(name) or "" for name in names]
    if not any(values):
        return None
    missing = [name for name, value in zip(names, values) if not value]
    if missing:
        sys.exit(f"Notarizing needs {', '.join(missing)} as well.")
    if not identity:
        sys.exit("Notarizing needs MACOS_SIGNING_IDENTITY: Apple only notarizes apps signed with a Developer ID.")
    apple_id, team, password = values
    return ["--apple-id", apple_id, "--team-id", team, "--password", password]


def notarize(path, credentials):
    """Sends the disk image to Apple, waits for the verdict and staples the ticket to it,
    so Gatekeeper accepts it without asking, even offline."""
    submitted = subprocess.run(
        ["xcrun", "notarytool", "submit", str(path), *credentials, "--wait", "--output-format", "json"],
        capture_output=True, text=True,
    )
    print(submitted.stderr, end="", file=sys.stderr)
    submission = {}
    for text in (submitted.stdout, *reversed(submitted.stdout.splitlines())):
        try:
            submission = json.loads(text)
            break
        except json.JSONDecodeError:
            continue
    status = submission.get("status") if isinstance(submission, dict) else None
    if submitted.returncode != 0 or status != "Accepted":
        if isinstance(submission, dict) and submission.get("id"):
            # Apple's log names each file it refused and why.
            subprocess.run(["xcrun", "notarytool", "log", submission["id"], *credentials])
        sys.exit(f"Apple did not notarize {path.name}: {status or submitted.stdout.strip() or 'no answer'}")
    subprocess.run(["xcrun", "stapler", "staple", str(path)], check=True)
    subprocess.run(["xcrun", "stapler", "validate", str(path)], check=True)


def package_macos(stage, binary_dir, version, output):
    # A Developer ID ("Developer ID Application: Name (TEAMID)" or its SHA-1) from the
    # keychain; without one the app is signed ad hoc and macOS asks before its first start.
    identity = os.environ.get("MACOS_SIGNING_IDENTITY") or None
    credentials = notary_credentials(identity)
    icons = stage / "icons"
    subprocess.run([str(binary_dir / "janus-icons"), str(icons)], check=True)
    volume = stage / "volume"
    app = volume / "Janus.app"
    contents = app / "Contents"
    executable = contents / "MacOS"
    executable.mkdir(parents=True)
    shutil.copy2(binary_dir / "janus", executable / "Janus")
    resources = contents / "Resources"
    copy_licenses(resources)
    shutil.copy2(icons / "app.icns", resources)
    with (contents / "Info.plist").open("wb") as plist:
        plistlib.dump({
            "CFBundleName": "Janus",
            "CFBundleIdentifier": DESKTOP_ID,
            "CFBundleExecutable": "Janus",
            "CFBundleIconFile": "app.icns",
            "CFBundlePackageType": "APPL",
            "CFBundleVersion": version,
            "CFBundleShortVersionString": version,
            "LSMinimumSystemVersion": "12.0",
            "NSHighResolutionCapable": True,
            # The languages Janus speaks, so the system's own panels, such as the
            # folder picker's buttons and sidebar, follow a Chinese system too.
            "CFBundleDevelopmentRegion": "en",
            "CFBundleLocalizations": ["en", "zh-Hans", "zh-Hant"],
            # Drawing with OpenGL turns on the discrete graphics chip of a Mac that
            # has two, draining its battery, unless the bundle says it can use either.
            "NSSupportsAutomaticGraphicsSwitching": True,
        }, plist)
    if identity:
        # The hardened runtime and a secure timestamp are what notarization requires.
        subprocess.run([
            "codesign", "--force", "--options", "runtime", "--timestamp", "--sign", identity, str(app),
        ], check=True)
    else:
        subprocess.run(["codesign", "--force", "--sign", "-", str(app)], check=True)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)
    (volume / "Applications").symlink_to("/Applications", target_is_directory=True)
    subprocess.run([
        "hdiutil", "create", "-volname", "Janus", "-srcfolder", str(volume),
        "-fs", "HFS+", "-format", "UDZO", str(output),
    ], check=True)
    if identity:
        subprocess.run(["codesign", "--force", "--timestamp", "--sign", identity, str(output)], check=True)
    if credentials:
        notarize(output, credentials)


def signtool():
    """signtool.exe from PATH, or from the newest Windows 10/11 SDK installed."""
    found = shutil.which("signtool.exe")
    if found:
        return found
    kits = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")) / "Windows Kits/10/bin"
    tools = sorted(
        kits.glob("10.*/x64/signtool.exe"),
        key=lambda tool: tuple(int(part) if part.isdigit() else 0 for part in tool.parent.parent.name.split(".")),
    )
    if not tools:
        sys.exit("Signing needs signtool.exe, which comes with the Windows SDK.")
    return str(tools[-1])


@contextlib.contextmanager
def windows_signing():
    """Yields a function that signs a file with the certificate in WINDOWS_CERTIFICATE (a
    .pfx in base64, its password in WINDOWS_CERTIFICATE_PASSWORD), or that does nothing
    when there is none. The .pfx is written outside the output folder and removed after."""
    certificate = os.environ.get("WINDOWS_CERTIFICATE")
    if not certificate:
        yield lambda path: None
        return
    password = os.environ.get("WINDOWS_CERTIFICATE_PASSWORD") or ""
    tool = signtool()
    with tempfile.TemporaryDirectory() as directory:
        pfx = Path(directory) / "certificate.pfx"
        pfx.write_bytes(base64.b64decode(certificate))

        def sign(path):
            run_with_secret([
                tool, "sign", "/f", str(pfx), *(["/p", password] if password else []),
                "/fd", "SHA256", "/tr", WINDOWS_TIMESTAMP_URL, "/td", "SHA256", "/d", "Janus", str(path),
            ], f"signtool could not sign {path.name}; check WINDOWS_CERTIFICATE and its password.")
            subprocess.run([tool, "verify", "/pa", str(path)], check=True)

        yield sign


def check_installer_licenses(project, licenses):
    """Ends packaging when the installer leaves out a license file the other packages
    carry: WiX installs only the files windows.wxs names one by one."""
    listed = set(re.findall(r"\\licenses\\([^\"\\]+)\"", project.read_text(encoding="utf-8")))
    present = {path.name for path in licenses.iterdir() if path.is_file()}
    if listed != present:
        sys.exit(
            f"{project.name} must install every file in licenses/: "
            f"missing {sorted(present - listed)}, not there {sorted(listed - present)}"
        )


def package_windows(stage, binary_dir, version, output):
    payload = stage / "payload"
    copy_licenses(payload)
    write_license_rtf(payload / "LICENSE.rtf")
    shutil.copy2(binary_dir / "janus.exe", payload)

    wix_bin = Path(os.environ["WIX"]) / "bin" if "WIX" in os.environ else Path()
    project = ROOT / "script/packaging/windows.wxs"
    check_installer_licenses(project, payload / "licenses")
    obj = stage / "Janus.wixobj"
    with windows_signing() as sign:
        # The program is signed before it goes into the installer and the portable zip.
        sign(payload / "janus.exe")
        subprocess.run([
            shutil.which("candle.exe") or str(wix_bin / "candle.exe"),
            "-nologo", "-arch", "x64", f"-dVersion={version}", f"-dPayload={payload}",
            f"-dIcon={ROOT / 'assets/icons/app.ico'}", "-out", str(obj), str(project),
        ], check=True)
        subprocess.run([
            shutil.which("light.exe") or str(wix_bin / "light.exe"),
            "-nologo", "-ext", "WixUIExtension", "-cultures:en-us", "-spdb",
            "-out", str(output), str(obj),
        ], check=True)
        sign(output)
    package_windows_portable(payload, output.with_name(output.name.removesuffix(".msi") + ".zip"))


def package_windows_portable(payload, output):
    """A zip to run without installing: the program and its licenses in one folder. It
    keeps its data where the installed app does, in %LOCALAPPDATA%\\Janus."""
    name = output.name.removesuffix(".zip")
    with zipfile.ZipFile(output, "w", zipfile.ZIP_DEFLATED) as archive:
        for path in sorted(payload.rglob("*")):
            if path.is_file() and path.name != "LICENSE.rtf":
                archive.write(path, f"{name}/{path.relative_to(payload).as_posix()}")


def write_license_rtf(destination):
    license_text = (ROOT / "LICENSE").read_text(encoding="ascii")
    escaped = license_text.replace("\\", r"\\").replace("{", r"\{").replace("}", r"\}")
    destination.write_text(
        r"{\rtf1\ansi\deff0{\fonttbl{\f0 Segoe UI;}}\f0\fs18 "
        + escaped.replace("\n", "\\par\n") + "}",
        encoding="ascii",
    )


def appstream_metainfo(version):
    """The AppStream description of Janus, for software centers."""
    screenshots = "https://raw.githubusercontent.com/1in0511/janus-ai/main/assets/screenshots"
    return f"""<?xml version="1.0" encoding="UTF-8"?>
<component type="desktop-application">
  <id>{DESKTOP_ID}</id>
  <metadata_license>CC0-1.0</metadata_license>
  <project_license>Apache-2.0</project_license>
  <name>Janus</name>
  <summary>A desktop agent for your workspace</summary>
  <summary xml:lang="zh-CN">工作区桌面 Agent</summary>
  <description>
    <p>Janus works on the files of a folder you choose with the model service of your choice: it reads, searches and edits them and runs commands in a sandbox, and what a reply changed can be put back.</p>
    <p xml:lang="zh-CN">Janus 使用你选择的模型服务处理你指定文件夹中的文件：读取、搜索和修改文件，并在沙箱中运行命令；回复做出的修改可以撤销。</p>
    <p>Every request and reply stays verbatim on this computer, and each model call gets a bounded context rebuilt for it instead of a compacted history. Plain chats, attachments, MCP tools and web search are included.</p>
    <p xml:lang="zh-CN">每次请求和回复都原样保存在本机；每次调用模型时都会重新组装有界的上下文，而不是压缩历史。同时支持普通对话、附件、MCP 工具和网络搜索。</p>
  </description>
  <launchable type="desktop-id">{DESKTOP_ID}.desktop</launchable>
  <icon type="stock">janus</icon>
  <categories>
    <category>Development</category>
  </categories>
  <keywords>
    <keyword>AI</keyword>
    <keyword>agent</keyword>
    <keyword>chat</keyword>
    <keyword>LLM</keyword>
  </keywords>
  <url type="homepage">https://github.com/1in0511/janus-ai</url>
  <url type="bugtracker">https://github.com/1in0511/janus-ai/issues</url>
  <developer id="io.github.1in0511">
    <name>huey1in</name>
  </developer>
  <screenshots>
    <screenshot type="default">
      <caption>A workspace chat: the request, its tool calls, the changed file and the reply</caption>
      <image>{screenshots}/en-light.png</image>
    </screenshot>
    <screenshot>
      <image>{screenshots}/en-dark.png</image>
    </screenshot>
  </screenshots>
  <releases>
    <release version="{version}" date="{datetime.date.today().isoformat()}"/>
  </releases>
</component>
"""


def validate_linux_entries(desktop, metainfo):
    """Checks the desktop entry and the AppStream file with the freedesktop tools where
    they are installed, as on the release runner. An AppStream warning is printed; only
    an error, which software centers would reject the file for, ends packaging."""
    if shutil.which("desktop-file-validate"):
        subprocess.run(["desktop-file-validate", str(desktop)], check=True)
    if shutil.which("appstreamcli"):
        result = subprocess.run(
            ["appstreamcli", "validate", "--no-net", str(metainfo)],
            capture_output=True, text=True,
        )
        report = result.stdout + result.stderr
        print(report.strip())
        if any(line.startswith("E:") for line in report.splitlines()):
            sys.exit(f"{metainfo.name} is not valid AppStream metadata")


def package_linux(stage, binary_dir, version, output):
    icons = stage / "icons"
    subprocess.run([str(binary_dir / "janus-icons"), str(icons)], check=True)
    root = stage / "janus"
    executable = root / "usr/bin"
    executable.mkdir(parents=True)
    binaries = ("janus",)
    for binary in binaries:
        shutil.copy2(binary_dir / binary, executable)
    copy_licenses(root / "usr/share/doc/janus", license_name="copyright")
    for size, filename in (("scalable", "app.svg"), ("256x256", "app.png")):
        icon_dir = root / "usr/share/icons/hicolor" / size / "apps"
        icon_dir.mkdir(parents=True)
        shutil.copy2(icons / filename, icon_dir / f"janus{Path(filename).suffix}")
    applications = root / "usr/share/applications"
    applications.mkdir()
    (applications / f"{DESKTOP_ID}.desktop").write_text(
        "[Desktop Entry]\nType=Application\nName=Janus\n"
        # What launchers show under the name and find it by, as "AI" or "聊天".
        "GenericName=AI Agent\nGenericName[zh_CN]=AI 智能体\nGenericName[zh_TW]=AI 智慧體\n"
        "Comment=A desktop agent for your workspace\n"
        "Comment[zh_CN]=工作区桌面 Agent\nComment[zh_TW]=工作區桌面 Agent\n"
        "Keywords=AI;agent;assistant;chat;LLM;GPT;Claude;Gemini;DeepSeek;\n"
        "Keywords[zh_CN]=AI;智能体;助手;聊天;大模型;\nKeywords[zh_TW]=AI;智慧體;助理;聊天;大模型;\n"
        "Exec=/usr/bin/janus\nIcon=janus\n"
        f"StartupWMClass={DESKTOP_ID}\nCategories=Development;\nTerminal=false\n", encoding="utf-8",
    )

    # What software centers show for the package: Ubuntu's App Center, GNOME Software
    # and KDE Discover read it when the .deb is opened, apt the Description below.
    metainfo = root / "usr/share/metainfo"
    metainfo.mkdir(parents=True)
    (metainfo / f"{DESKTOP_ID}.metainfo.xml").write_text(appstream_metainfo(version), encoding="utf-8")

    validate_linux_entries(applications / f"{DESKTOP_ID}.desktop",
                           metainfo / f"{DESKTOP_ID}.metainfo.xml")

    metadata = (f"Section: devel\nPriority: optional\nMaintainer: {MAINTAINER}\n"
                "Homepage: https://github.com/1in0511/janus-ai\n")
    description = (
        "Description: Desktop AI agent for your workspace\n"
        " Janus works on the files of a folder you choose with the model service of\n"
        " your choice: it reads, searches and edits them and runs commands in a\n"
        " sandbox. Every request and reply stays verbatim on this computer, and each\n"
        " model call gets a bounded context rebuilt for it instead of a compacted\n"
        " history. Plain chats, attachments, MCP tools and web search are included.\n"
    )
    source_control = stage / "debian/control"
    source_control.parent.mkdir()
    source_control.write_text(
        f"Source: janus\n{metadata}\nPackage: janus\nArchitecture: any\n{description}",
        encoding="utf-8",
    )
    dependencies = subprocess.check_output([
        "dpkg-shlibdeps", "-O", *(f"-e{executable / binary}" for binary in binaries),
    ], cwd=stage, text=True).strip().removeprefix("shlibs:Depends=")
    architecture = subprocess.check_output(["dpkg", "--print-architecture"], text=True).strip()
    package_control = root / "DEBIAN/control"
    package_control.parent.mkdir()
    package_control.write_text(
        f"Package: janus\nVersion: {version}\nArchitecture: {architecture}\n{metadata}"
        f"Depends: {dependencies}, libegl1, libgl1, libxkbcommon-x11-0\n"
        f"Recommends: bubblewrap, fonts-noto-cjk, xdg-desktop-portal, zenity\n{description}",
        encoding="utf-8",
    )
    subprocess.run(["dpkg-deb", "--root-owner-group", "--build", str(root), str(output)], check=True)
    package_linux_portable(root, stage, output.with_name(output.name.removesuffix(".deb") + ".tar.gz"))


def package_linux_portable(root, stage, output):
    """A tarball for distributions without dpkg: the files the .deb installs, with a
    script that installs them for the current user."""
    name = output.name.removesuffix(".tar.gz")
    folder = stage / "portable" / name
    folder.mkdir(parents=True)
    shutil.copy2(root / "usr/bin/janus", folder)
    shutil.copy2(root / "usr/share/icons/hicolor/scalable/apps/janus.svg", folder)
    shutil.copy2(root / "usr/share/icons/hicolor/256x256/apps/janus.png", folder)
    shutil.copy2(root / f"usr/share/applications/{DESKTOP_ID}.desktop", folder)
    shutil.copytree(root / "usr/share/doc/janus", folder / "doc")
    script = folder / "install.sh"
    script.write_text(INSTALL_SH.replace("@DESKTOP_ID@", DESKTOP_ID), encoding="utf-8")
    script.chmod(0o755)

    def owned_by_root(info):
        info.uid = info.gid = 0
        info.uname = info.gname = "root"
        return info

    with tarfile.open(output, "w:gz") as archive:
        archive.add(folder, arcname=name, filter=owned_by_root)


def main():
    parser = argparse.ArgumentParser(description="Build the installer for this desktop OS")
    parser.add_argument("--binary-dir", type=Path, help="Previously built desktop binaries (default: target/release)")
    parser.add_argument("--out", type=Path, default=ROOT / "dist")
    args = parser.parse_args()
    system = platform.system()
    arch = {"AMD64": "x86_64", "ARM64": "arm64", "aarch64": "arm64"}.get(
        platform.machine(), platform.machine()
    )
    if system == "Windows" and arch != "x86_64":
        parser.error("The Windows installer requires an x64 build.")
    packagers = {
        "Darwin": ("macos", "dmg", package_macos),
        "Windows": ("windows", "msi", package_windows),
        "Linux": ("linux", "deb", package_linux),
    }
    if system not in packagers:
        parser.error(f"Installer packaging is unavailable on {system}.")
    version = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(encoding="utf-8"), re.M)[1]
    os_name, extension, package = packagers[system]
    filename = f"Janus-{version}-{os_name}-{arch}.{extension}"
    output = args.out.resolve()
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as directory:
        stage = Path(directory)
        package(stage, (args.binary_dir or ROOT / 'target/release').resolve(), version, stage / filename)
        # The installer, and on Linux a portable tarball beside it.
        for built in sorted(stage.glob(f"Janus-{version}-*")):
            built.replace(output / built.name)
            print(output / built.name)


if __name__ == "__main__":
    main()
