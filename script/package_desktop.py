import argparse
import os
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DESKTOP_ID = "local.janus.desktop"
MAINTAINER = "huey1in <204129337+1in0511@users.noreply.github.com>"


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


def package_macos(stage, binary_dir, version, output):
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
        }, plist)
    subprocess.run(["codesign", "--force", "--sign", "-", str(app)], check=True)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)
    (volume / "Applications").symlink_to("/Applications", target_is_directory=True)
    subprocess.run([
        "hdiutil", "create", "-volname", "Janus", "-srcfolder", str(volume),
        "-fs", "HFS+", "-format", "UDZO", str(output),
    ], check=True)


def package_windows(stage, binary_dir, version, output):
    payload = stage / "payload"
    copy_licenses(payload)
    write_license_rtf(payload / "LICENSE.rtf")
    shutil.copy2(binary_dir / "janus.exe", payload)

    wix_bin = Path(os.environ["WIX"]) / "bin" if "WIX" in os.environ else Path()
    project = ROOT / "script/packaging/windows.wxs"
    obj = stage / "Janus.wixobj"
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


def write_license_rtf(destination):
    license_text = (ROOT / "LICENSE").read_text(encoding="ascii")
    escaped = license_text.replace("\\", r"\\").replace("{", r"\{").replace("}", r"\}")
    destination.write_text(
        r"{\rtf1\ansi\deff0{\fonttbl{\f0 Segoe UI;}}\f0\fs18 "
        + escaped.replace("\n", "\\par\n") + "}",
        encoding="ascii",
    )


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
        "[Desktop Entry]\nType=Application\nName=Janus\nExec=/usr/bin/janus\nIcon=janus\n"
        f"StartupWMClass={DESKTOP_ID}\nCategories=Development;\nTerminal=false\n", encoding="utf-8",
    )

    metadata = (f"Section: devel\nPriority: optional\nMaintainer: {MAINTAINER}\n"
                "Homepage: https://github.com/1in0511/janus-ai\n")
    description = "Description: Desktop workspace agent\n"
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
        f"Recommends: bubblewrap, fonts-noto-cjk, xdg-desktop-portal\n{description}",
        encoding="utf-8",
    )
    subprocess.run(["dpkg-deb", "--root-owner-group", "--build", str(root), str(output)], check=True)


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
    version = re.search(r'^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]
    os_name, extension, package = packagers[system]
    filename = f"Janus-{version}-{os_name}-{arch}.{extension}"
    output = args.out.resolve()
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as directory:
        stage = Path(directory)
        package(stage, (args.binary_dir or ROOT / 'target/release').resolve(), version, stage / filename)
        (stage / filename).replace(output / filename)
    print(output / filename)


if __name__ == "__main__":
    main()
