import argparse
import shutil
import subprocess
from pathlib import Path
from shutil import copyfile
from tempfile import TemporaryDirectory


def main():
    parser = argparse.ArgumentParser(
        description="Build the PlayPort executable for Windows x64 and, with "
        "--installer, its Velopack installer and update packages."
    )
    parser.add_argument(
        "--target", choices=("msvc", "gnullvm"), default="msvc",
        help="compiler toolchain (default: msvc)",
    )
    parser.add_argument(
        "--installer", action="store_true",
        help="also pack the installer, portable zip and update packages with vpk "
        "into target/dist/velopack (needs the vpk .NET tool)",
    )
    parser.add_argument(
        "--release-notes", type=Path,
        help="Markdown release notes to embed in the update package",
    )
    args = parser.parse_args()
    if args.installer and args.target != "msvc":
        parser.error("--installer packs the msvc build only")

    project = Path(__file__).resolve().parents[2]
    build_dir = project / "target"
    target = f"x86_64-pc-windows-{args.target}"
    command = [
        "cargo", "rustc", "--release", "--locked", "--bin", "playport",
        "--target-dir", str(build_dir), "--target", target,
    ]
    if args.target == "gnullvm":
        # Link the MinGW runtime into the executable so Windows does not need libunwind.dll.
        command.extend(["--", "-C", "target-feature=+crt-static"])
    subprocess.run(command, cwd=project, check=True)

    package_id = subprocess.check_output(
        ["cargo", "pkgid", "--locked"], cwd=project, text=True
    ).strip()
    version = package_id.rsplit("#", 1)[-1].rsplit("@", 1)[-1]
    suffix = "" if args.target == "msvc" else "-gnullvm"
    executable = build_dir / target / "release" / "playport.exe"
    package = build_dir / "dist" / f"playport-v{version}-windows-x64{suffix}.exe"
    package.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix=".playport-", dir=package.parent) as staging_dir:
        staged = Path(staging_dir) / package.name
        copyfile(executable, staged)
        staged.replace(package)
    print(package)
    if args.installer:
        pack_installer(project, executable, version, args.release_notes)


# The installer's id names the install folder, %LOCALAPPDATA%\PlayPort.App.
# It must differ from %LOCALAPPDATA%\PlayPort, where the profiles live,
# because uninstalling removes the install folder.
PACK_ID = "PlayPort.App"


def pack_installer(project, executable, version, release_notes):
    """Packs the installer, the portable zip and the full and delta update
    packages into target/dist/velopack. Deltas are made against an earlier
    release already in that folder, such as one fetched with
    `vpk download github`."""
    vpk = shutil.which("vpk")
    if vpk is None:
        raise SystemExit(
            "vpk is missing: install it with "
            "`dotnet tool install -g vpk --version 1.2.161` (needs the .NET 8 SDK)."
        )
    dist = project / "target" / "dist"
    publish = dist / "publish"
    if publish.exists():
        shutil.rmtree(publish)
    publish.mkdir(parents=True)
    copyfile(executable, publish / "playport.exe")
    command = [
        vpk, "pack",
        "--packId", PACK_ID,
        "--packVersion", version,
        "--packDir", str(publish),
        "--mainExe", "playport.exe",
        "--packTitle", "PlayPort",
        "--packAuthors", "PlayPort",
        "--icon", str(project / "packaging" / "windows" / "playport.ico"),
        "--splashImage", str(project / "assets" / "playport-logo.png"),
        "--outputDir", str(dist / "velopack"),
    ]
    if release_notes is not None:
        command.extend(["--releaseNotes", str(release_notes)])
    subprocess.run(command, cwd=project, check=True)
    print(dist / "velopack")


if __name__ == "__main__":
    main()
