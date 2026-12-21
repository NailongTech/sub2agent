#!/usr/bin/env bash
# Packs the npm packages of dist/npm, installs them the way a user does
# (npm i -g, into a throwaway prefix, from tarballs only: no registry), and
# runs every command they provide. Runs on Linux, macOS and Windows (Git Bash).
#
#   scripts/npm-smoke.sh dist/npm [PREVIOUS_DIST_NPM_DIR]
set -euo pipefail

pkgdir=$(cd "${1:?usage: npm-smoke.sh DIST_NPM_DIR [PREVIOUS_DIST_NPM_DIR]}" && pwd)
# Git Bash paths are for the shell. Node resolves this from its native cwd.
version=$(cd "$pkgdir/sub2agent" && node -p 'require("./package.json").version')
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Ensure a bad command or a stale installation cannot access a real account.
unset SUB2AGENT_TOKEN SUB2AGENT_SERVER SUB2AGENT_PROG
export SUB2AGENT_CONFIG="$work/config.toml"
export npm_config_offline=true
platform=$(node -p 'process.platform + "-" + process.arch')
mkdir -p "$work/tgz"
for dir in "$platform" sub2agent sub2agent-cli; do
  (cd "$pkgdir/$dir" && npm pack --silent --pack-destination "$work/tgz" >/dev/null)
done
plat_tgz=$(ls "$work"/tgz/sub2agent-"$platform"-*.tgz)
main_tgz=$work/tgz/sub2agent-$version.tgz
alias_tgz=$work/tgz/sub2agent-cli-$version.tgz

# The tarball must keep the binary executable: npm only fixes modes of bins.
if [ "${platform%%-*}" != win32 ]; then
  tar -tvzf "$plat_tgz" | grep -E '^-rwx.* package/bin/sub2agent$' >/dev/null \
    || { echo "FAIL: $plat_tgz lost the executable bit"; exit 1; }
fi

check() { # check PREFIX: run sub and sub2agent from that global prefix
  local bindir=$1/bin
  if [ "${platform%%-*}" = win32 ]; then bindir=$1; fi
  for cmd in sub sub2agent; do
    out=$("$bindir/$cmd" --version)
    [ "$out" = "$cmd $version" ] || { echo "FAIL: $cmd --version printed '$out', want '$cmd $version'"; exit 1; }
    echo "ok: $cmd --version -> $out"
  done
  # Exit codes pass through the launcher.
  set +e
  "$bindir/sub" --no-such-flag >/dev/null 2>&1
  rc=$?
  set -e
  [ "$rc" -ne 0 ] || { echo "FAIL: a failing sub exited 0 through the launcher"; exit 1; }
  echo "ok: failing exit status passes through ($rc)"
}

# --offline: dependencies resolve from the tarballs given, never a registry.
echo "== sub2agent"
npm i -g --offline --no-audit --no-fund --prefix "$work/p1" "$plat_tgz" "$main_tgz" >/dev/null
check "$work/p1"

if [ -n "${2:-}" ]; then
  echo "== upgrade the previous client"
  old=$(cd "$2" && pwd)
  old_version=$(cd "$old/sub2agent" && node -p 'require("./package.json").version')
  mkdir -p "$work/old"
  for dir in "$platform" sub2agent; do
    (cd "$old/$dir" && npm pack --silent --pack-destination "$work/old" >/dev/null)
  done
  npm i -g --offline --no-audit --no-fund --prefix "$work/upgrade" "$work"/old/*.tgz >/dev/null
  version=$old_version check "$work/upgrade"
  npm i -g --offline --no-audit --no-fund --prefix "$work/upgrade" "$plat_tgz" "$main_tgz" >/dev/null
  check "$work/upgrade"
fi

# The alias shares the command names, so a global install beside sub2agent
# would collide: install it into a project and run its own bin scripts,
# which must reach the launcher inside the sub2agent dependency.
echo "== sub2agent-cli (alias)"
mkdir -p "$work/proj" && (cd "$work/proj" && npm init -y >/dev/null \
  && npm i --offline --no-audit --no-fund "$plat_tgz" "$main_tgz" "$alias_tgz" >/dev/null)
for cmd in sub sub2agent; do
  out=$(node "$work/proj/node_modules/sub2agent-cli/bin/$cmd.js" --version)
  [ "$out" = "$cmd $version" ] || { echo "FAIL: sub2agent-cli $cmd printed '$out'"; exit 1; }
  echo "ok: sub2agent-cli $cmd --version -> $out"
done

echo "npm smoke passed for $version on $platform"
