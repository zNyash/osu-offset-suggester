#!/bin/sh
# osu! Offset Suggester installer for Linux: installs, updates and uninstalls. Run it again any time.
#   curl -fsSL https://github.com/zNyash/osu-offset-suggester/releases/latest/download/install.sh | sh
#   ... | sh -s -- --uninstall           options go after "sh -s --" (see --help)
# A copy is kept in the data folder as setup.sh; the app runs it with --update when a newer release is out.
# Everything sits in functions and main is called on the last line, so a download cut off part-way runs
# nothing. Keep it POSIX sh.

REPO="zNyash/osu-offset-suggester"
APP="osu-offset-suggester"
TARGET="x86_64-unknown-linux-musl"

usage() {
  cat <<'USAGE'
Usage: sh install.sh [options]     (one-line installer: curl ... | sh -s -- [options])
  (no option)        install, or update to the newest release
  --update           same, with less output (what the app runs)
  --version X.Y.Z    install that release instead of the newest
  --uninstall        remove the app (your history and settings are kept)
  --delete-data      with --uninstall: also delete your history and settings
USAGE
}

say() { printf '%s\n' "$*"; }
die() { printf 'Error: %s\n' "$*" >&2; exit 1; }

# Paths. OOS_PREFIX stands in for $HOME in tests.
set_paths() {
  home="${OOS_PREFIX:-$HOME}"
  [ -n "$home" ] || die "HOME is not set"
  bin_dir="$home/.local/bin"
  share_dir="${XDG_DATA_HOME:-$home/.local/share}"
  data_dir="$share_dir/$APP"
  config_dir="${XDG_CONFIG_HOME:-$home/.config}/$APP"
  binary="$bin_dir/$APP"
  launcher="$share_dir/applications/$APP.desktop"
  kept_script="$data_dir/setup.sh"
  version_file="$data_dir/installed-version"
}

valid_version() {
  printf '%s' "$1" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$'
}

# The newest stable release, from the redirect of releases/latest (no API, no rate limit).
latest_version() {
  if [ -n "${OOS_LATEST:-}" ]; then
    say "$OOS_LATEST"
    return
  fi
  curl -sI -o /dev/null -w '%{redirect_url}' --max-time 10 "https://github.com/$REPO/releases/latest" |
    sed -n 's|.*/releases/tag/v\([^/]*\)$|\1|p' | tr -d '\r'
}

# fetch NAME: downloads NAME from the release into $tmp. OOS_BASE_URL replaces GitHub in tests.
fetch() {
  base="${OOS_BASE_URL:-https://github.com/$REPO/releases/download}/v$version"
  curl -fsSL --retry 2 -o "$tmp/$1" "$base/$1" || die "couldn't download $1"
}

# verify NAME: checks $tmp/NAME against SHA256SUMS.txt.
verify() {
  expected=$(awk -v name="$1" '$2 == name || $2 == "*" name { print $1 }' "$tmp/SHA256SUMS.txt")
  [ -n "$expected" ] || die "$1 is missing from SHA256SUMS.txt"
  actual=$(sha256sum "$tmp/$1" | cut -d' ' -f1)
  [ "$expected" = "$actual" ] || die "$1 doesn't match its checksum; nothing was changed"
}

write_launcher() {
  mkdir -p "$(dirname "$launcher")"
  cat >"$launcher" <<EOF
[Desktop Entry]
Type=Application
Name=osu! Offset Suggester
Comment=Suggest global and per-beatmap offsets for osu! stable
Exec="$binary"
Icon=utilities-terminal
Terminal=true
Categories=Game;
Keywords=osu;offset;rhythm;
EOF
}

act_install() {
  command -v curl >/dev/null 2>&1 || die "curl is needed; install it and run this again"
  if [ -z "$version" ]; then
    version=$(latest_version)
    [ -n "$version" ] || die "couldn't find the newest release (offline?)"
  fi
  valid_version "$version" || die "not a release version: $version"

  installed=""
  [ -r "$version_file" ] && installed=$(cat "$version_file")
  if [ "$installed" = "$version" ] && [ -x "$binary" ] && [ "$pinned" = 0 ]; then
    say "Already on the newest version ($version)."
    return
  fi

  tmp=$(mktemp -d) || die "couldn't create a temp folder"
  trap 'rm -rf "$tmp"' EXIT
  archive="$APP-v$version-$TARGET.tar.gz"
  [ "$quiet" = 1 ] || say "Downloading $APP $version…"
  fetch SHA256SUMS.txt
  fetch "$archive"
  fetch install.sh
  verify "$archive"
  verify install.sh
  tar -xzf "$tmp/$archive" -C "$tmp" || die "couldn't unpack $archive"
  [ -f "$tmp/$APP-v$version-$TARGET/$APP" ] || die "$archive has no $APP binary"

  mkdir -p "$bin_dir" "$data_dir"
  # Rename over the old binary, so a running copy keeps working until it restarts.
  cp "$tmp/$APP-v$version-$TARGET/$APP" "$binary.new"
  chmod 755 "$binary.new"
  mv -f "$binary.new" "$binary"
  cp "$tmp/install.sh" "$kept_script.new"
  mv -f "$kept_script.new" "$kept_script"
  say "$version" >"$version_file"
  write_launcher

  if [ -n "$installed" ]; then
    say "Updated $installed → $version."
  else
    say "Installed $version to $binary."
  fi
  if [ "$quiet" = 0 ]; then
    case ":$PATH:" in
      *":$bin_dir:"*) ;;
      *) say "Add $bin_dir to your PATH to run it as '$APP', or open it from your app launcher." ;;
    esac
    if [ -e "/usr/bin/$APP" ]; then
      say "An older pacman install is still in /usr/bin. Remove it with: sudo pacman -R $APP"
    fi
  fi
}

act_uninstall() {
  rm -f "$binary" "$launcher" "$kept_script" "$version_file"
  if [ "$delete_data" = 1 ]; then
    rm -rf "$data_dir" "$config_dir"
    say "Removed $APP and your history and settings."
  else
    rmdir "$data_dir" 2>/dev/null
    say "Removed $APP. Your history and settings are kept in $data_dir and $config_dir."
  fi
}

main() {
  quiet=0
  pinned=0
  version=""
  uninstall=0
  delete_data=0
  while [ $# -gt 0 ]; do
    case "$1" in
      --update) quiet=1 ;;
      --version)
        [ $# -ge 2 ] || die "--version needs a value"
        version="$2"
        pinned=1
        shift
        ;;
      --uninstall) uninstall=1 ;;
      --delete-data) delete_data=1 ;;
      -h | --help) usage; exit 0 ;;
      *) usage >&2; exit 2 ;;
    esac
    shift
  done
  [ "$delete_data" = 0 ] || [ "$uninstall" = 1 ] || die "--delete-data only goes with --uninstall"

  set_paths
  if [ "$uninstall" = 1 ]; then
    act_uninstall
  else
    act_install
  fi
}

main "$@"
