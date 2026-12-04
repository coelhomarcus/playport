import argparse
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile


def main():
    parser = argparse.ArgumentParser(
        description="Build the portable PlayPort archive for Windows x64."
    )
    parser.add_argument(
        "--target", choices=("msvc", "gnullvm"), default="msvc",
        help="compiler toolchain (default: msvc)",
    )
    args = parser.parse_args()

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
    archive = build_dir / "dist" / f"playport-v{version}-windows-x64{suffix}.zip"
    archive.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix=".playport-", dir=archive.parent) as staging_dir:
        staged_archive = Path(staging_dir) / archive.name
        with ZipFile(staged_archive, "w", compression=ZIP_DEFLATED) as package:
            package.write(executable, "PlayPort.exe")
        staged_archive.replace(archive)
    print(archive)


if __name__ == "__main__":
    main()
