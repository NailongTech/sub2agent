#!/bin/sh
# Print the SDK root for cargo-zigbuild. Zig supplies libSystem but not the
# macOS framework stubs needed by the native certificate and proxy libraries.
# Prefer an existing SDK. Otherwise cache only text-based linker definitions
# from the archive recommended by cargo-zigbuild. No SDK files are shipped.
set -eu

check() {
  for name in CoreFoundation Security SystemConfiguration; do
    test -f "$1/System/Library/Frameworks/$name.framework/$name.tbd" || return 1
  done
  test -f "$1/usr/lib/libiconv.tbd"
}

if [ -z "${SDKROOT:-}" ] && command -v xcrun >/dev/null; then
  SDKROOT=$(xcrun --sdk macosx --show-sdk-path)
fi
if [ -n "${SDKROOT:-}" ]; then
  check "$SDKROOT" || { echo "SDKROOT lacks macOS framework or libiconv stubs: $SDKROOT" >&2; exit 1; }
  cd "$SDKROOT" && pwd
  exit
fi

cache=${1:?usage: darwin-sdk.sh CACHE_DIR}
sdk=MacOSX11.3.sdk
sha=cd4f08a75577145b8f05245a2975f7c81401d75e9535dcffbb879ee1deefcbf4
mkdir -p "$cache"
cd "$cache"
if [ ! -d "$sdk" ]; then
  tmp=$(mktemp -d ./sdk.XXXXXXXX)
  trap 'rm -rf "$tmp"' EXIT
  curl -fsSL --retry 3 --proto '=https' \
    "https://github.com/phracker/MacOSX-SDKs/releases/download/11.3/$sdk.tar.xz" -o "$tmp/sdk.tar.xz"
  (cd "$tmp" && echo "$sha  sdk.tar.xz" | sha256sum -c - >&2)
  fw=$sdk/System/Library/Frameworks
  tar -xJf "$tmp/sdk.tar.xz" -C "$tmp" \
    "$sdk/SDKSettings.json" "$sdk/SDKSettings.plist" \
    "$fw/CoreFoundation.framework/Versions/A/CoreFoundation.tbd" \
    "$fw/Security.framework/Versions/A/Security.tbd" \
    "$fw/SystemConfiguration.framework/Versions/A/SystemConfiguration.tbd" \
    "$sdk/usr/lib/libiconv.2.tbd" "$sdk/usr/lib/libcharset.1.tbd" "$sdk/usr/lib/libobjc.A.tbd"
  for name in CoreFoundation Security SystemConfiguration; do
    ln -s "Versions/A/$name.tbd" "$tmp/$fw/$name.framework/$name.tbd"
  done
  ln -s libiconv.2.tbd "$tmp/$sdk/usr/lib/libiconv.tbd"
  mv "$tmp/$sdk" .
fi
check "$sdk" || { echo "Incomplete SDK stubs in $PWD/$sdk" >&2; exit 1; }
printf '%s\n' "$PWD/$sdk"
