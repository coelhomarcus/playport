import argparse
import subprocess
from pathlib import Path
from shutil import copyfile
from tempfile import TemporaryDirectory


def main():
    parser = argparse.ArgumentParser(
        description="Build the portable PlayPort executable for Windows x64."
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
    package = build_dir / "dist" / f"playport-v{version}-windows-x64{suffix}.exe"
    package.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix=".playport-", dir=package.parent) as staging_dir:
        staged = Path(staging_dir) / package.name
        copyfile(executable, staged)
        staged.replace(package)
    print(package)


if __name__ == "__main__":
    main()
