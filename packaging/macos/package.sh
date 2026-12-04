#!/bin/sh
set -eu

if [ "$(uname -s)" != Darwin ]; then
    printf '%s\n' 'Run this script on macOS with the Xcode command-line tools installed.' >&2
    exit 1
fi

cd "$(dirname "$0")/../.."
project_dir=$(pwd -P)
build_dir="$project_dir/target"
dist_dir="$build_dir/dist"
plist="$project_dir/packaging/macos/Info.plist"
arm_target=aarch64-apple-darwin
intel_target=x86_64-apple-darwin

plutil -lint "$plist"
deployment_target=$(plutil -extract LSMinimumSystemVersion raw -o - "$plist")
executable=$(plutil -extract CFBundleExecutable raw -o - "$plist")
version=$(cargo pkgid --locked)
version=${version##*#}
version=${version##*@}
package_name="playport-v$version-macos-universal.dmg"
MACOSX_DEPLOYMENT_TARGET="$deployment_target" cargo build --release --locked \
    --target-dir "$build_dir" --target "$arm_target" --target "$intel_target"

mkdir -p "$dist_dir"
staging_dir=$(mktemp -d "$dist_dir/.playport.XXXXXXXX")
trap 'rm -rf "$staging_dir"' EXIT
trap 'exit 1' HUP INT TERM

volume="$staging_dir/volume"
app="$volume/PlayPort.app"
binary="$app/Contents/MacOS/$executable"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$plist" "$app/Contents/Info.plist"
cp "$project_dir/packaging/macos/PlayPort.icns" "$app/Contents/Resources/"
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
xcrun lipo -create \
    "$build_dir/$arm_target/release/$executable" \
    "$build_dir/$intel_target/release/$executable" \
    -output "$binary"
chmod 755 "$binary"
xcrun lipo "$binary" -verify_arch arm64 x86_64

codesign --force --sign - "$app"
codesign --verify --strict --all-architectures "$app"
ln -s /Applications "$volume/Applications"
hdiutil create -volname PlayPort -format UDZO -fs HFS+ -srcfolder "$volume" "$staging_dir/$package_name"
hdiutil verify "$staging_dir/$package_name"
mv -f "$staging_dir/$package_name" "$dist_dir/$package_name"
printf '%s\n' "$dist_dir/$package_name"
