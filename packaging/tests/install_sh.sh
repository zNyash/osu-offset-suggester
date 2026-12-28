#!/bin/sh
# Tests for packaging/install.sh against a fake release folder on disk (no network).
#   sh packaging/tests/install_sh.sh
set -u

repo=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
script="$repo/packaging/install.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0
target="x86_64-unknown-linux-musl"
app="osu-offset-suggester"

# release VERSION [broken]: a fake release whose "binary" prints its version.
release() {
  dir="$work/releases/v$1"
  name="$app-v$1-$target"
  mkdir -p "$dir/$name"
  printf '#!/bin/sh\necho %s\n' "$1" >"$dir/$name/$app"
  chmod 755 "$dir/$name/$app"
  tar -C "$dir" -czf "$dir/$name.tar.gz" "$name"
  rm -rf "${dir:?}/$name"
  cp "$script" "$dir/install.sh"
  (cd "$dir" && sha256sum "$name.tar.gz" install.sh >SHA256SUMS.txt)
  if [ "${2:-}" = broken ]; then
    printf 'corrupted' >>"$dir/$name.tar.gz"
  fi
}

# run_installer HOME VERSION [args...]
run_installer() {
  home="$1" latest="$2"
  shift 2
  OOS_PREFIX="$home" OOS_LATEST="$latest" OOS_BASE_URL="file://$work/releases" \
    XDG_DATA_HOME="" XDG_CONFIG_HOME="" PATH="$PATH" sh "$script" "$@" >"$work/out" 2>&1
}

check() {  # check NAME CONDITION...
  name="$1"
  shift
  if "$@"; then
    printf 'ok   %s\n' "$name"
  else
    printf 'FAIL %s\n' "$name"
    sed 's/^/     | /' "$work/out"
    failures=$((failures + 1))
  fi
}

prints() { [ "$("$1")" = "$2" ]; }

release 1.0.0
release 1.1.0
release 1.2.0 broken

home="$work/home"
bin="$home/.local/bin/$app"
data="$home/.local/share/$app"

run_installer "$home" 1.0.0
check installs_binary prints "$bin" 1.0.0
check installs_launcher grep -q "Exec=\"$bin\"" "$home/.local/share/applications/$app.desktop"
check keeps_setup_script test -f "$data/setup.sh"

run_installer "$home" 1.1.0 --update
check update_replaces_binary prints "$bin" 1.1.0
check says_updated grep -q "Updated 1.0.0 → 1.1.0" "$work/out"

run_installer "$home" 1.1.0
check same_version_is_a_no_op grep -q "Already on the newest version" "$work/out"

if run_installer "$home" 1.2.0 --update; then broken_exit=0; else broken_exit=1; fi
check bad_checksum_fails test "$broken_exit" = 1
check bad_checksum_changes_nothing prints "$bin" 1.1.0

run_installer "$home" 1.1.0 --version 1.0.0
check version_pins_older_release prints "$bin" 1.0.0

echo '[]' >"$data/history.json"
run_installer "$home" 1.1.0 --uninstall
check uninstall_removes_app test ! -e "$bin" -a ! -e "$data/setup.sh"
check uninstall_keeps_data test -f "$data/history.json"

run_installer "$home" 1.1.0
run_installer "$home" 1.1.0 --uninstall --delete-data
check delete_data_removes_it test ! -e "$data"

if run_installer "$home" 1.1.0 --delete-data; then lone_exit=0; else lone_exit=1; fi
check delete_data_needs_uninstall test "$lone_exit" = 1

if [ "$failures" -gt 0 ]; then
  printf '%s failed\n' "$failures"
  exit 1
fi
echo "all passed"
