#!/usr/bin/env bash
# Installs (or upgrades) Tonelift.
#
#   ./install.sh                      # into ~/.local, no root needed
#   sudo ./install.sh --prefix /usr/local
#
# Options:
#   --prefix DIR        where to install (default: ~/.local)
#   --binary FILE       the Tonelift binary to install (default: bin/tlift next to this script in
#                       a release archive, else build one with cargo)
#   --destdir DIR       stage under DIR (for distribution packages); no system changes
#   --no-service        do not install the systemd user unit
#   --enable-service    also enable and start the service (routes system audio through Tonelift)
#
# What it never does: touch your settings and presets (~/.config/tonelift), enable or start the
# service unless asked, or restart a running Tonelift. An upgrade replaces the files listed in
# the previous install's manifest and keeps everything else.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
prefix="$HOME/.local"
binary=""
destdir=""
service=1
enable=0

die() { echo "install.sh: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix) prefix=${2:?--prefix needs a folder}; shift 2 ;;
        --prefix=*) prefix=${1#*=}; shift ;;
        --binary) binary=${2:?--binary needs a file}; shift 2 ;;
        --binary=*) binary=${1#*=}; shift ;;
        --destdir) destdir=${2:?--destdir needs a folder}; shift 2 ;;
        --destdir=*) destdir=${1#*=}; shift ;;
        --no-service) service=0; shift ;;
        --enable-service) enable=1; shift ;;
        -h|--help) sed -n '2,20p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) die "unknown option $1 (see --help)" ;;
    esac
done
[ "$enable" = 1 ] && [ "$service" = 0 ] && die "--enable-service and --no-service contradict each other"
[ "$enable" = 1 ] && [ -n "$destdir" ] && die "--enable-service cannot be used with --destdir"
prefix=${prefix%/}
case "$prefix" in
    /*) ;;
    *) die "--prefix must be an absolute path, not $prefix" ;;
esac
if [ "$(id -u)" = 0 ] && [ -z "$destdir" ] && [ "$prefix" = "$HOME/.local" ]; then
    die "running as root: pass --prefix (e.g. /usr/local), or run without sudo to install for yourself"
fi

# ---- the files to install ----------------------------------------------------------
# A release archive has bin/, LICENSE and (when it ships them) docs/ next to this script;
# a source tree has them in target/ and docs/ one level up. Docs that are missing are skipped.
if [ -f "$here/LICENSE" ]; then root=$here; else root=$(cd "$here/.." && pwd); fi
if [ -z "$binary" ]; then
    if [ -x "$here/bin/tlift" ]; then
        binary="$here/bin/tlift"
    elif [ -f "$root/Cargo.toml" ]; then
        command -v cargo >/dev/null || die "cargo is needed to build Tonelift (or pass --binary)"
        # Building as root would leave root-owned files in your source tree.
        [ "$(id -u)" = 0 ] && die "build first as yourself (cargo build --release), then: sudo $0 --binary target/release/tlift ..."
        echo "Building Tonelift (release)..."
        (cd "$root" && cargo build --release --locked -p tonelift-cli)
        binary="$root/target/release/tlift"
    else
        die "no Tonelift binary found (pass --binary)"
    fi
fi
[ -x "$binary" ] || die "$binary is not an executable"
version=$("$binary" --version | awk '{print $2}')
template="$here/tonelift.service.in"
[ -f "$template" ] || template="$root/packaging/tonelift.service.in"

bindir="$prefix/bin"
docdir="$prefix/share/doc/tonelift"
licdir="$prefix/share/licenses/tonelift"
datadir="$prefix/share/tonelift"
# systemd looks for user units in ~/.local/share/systemd/user and <prefix>/lib/systemd/user.
if [ "$prefix" = "$HOME/.local" ]; then
    unitdir="${XDG_DATA_HOME:-$HOME/.local/share}/systemd/user"
else
    unitdir="$prefix/lib/systemd/user"
fi
manifest="$datadir/installed-files"

# Only files under these folders are ever removed, whatever a manifest says.
config_dir="${TONELIFT_CONFIG_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/tonelift}"
state_dir="${XDG_STATE_HOME:-$HOME/.local/state}/tonelift"
removable() {
    case "$1" in
        *'/../'*|*'/..') return 1 ;;
        "$config_dir"|"$config_dir"/*|"$state_dir"|"$state_dir"/*) return 1 ;;
        "$prefix"/*|"$unitdir"/tonelift.service) return 0 ;;
        *) return 1 ;;
    esac
}

# ---- install ---------------------------------------------------------------------
new_files=()
put() { # put SOURCE DEST MODE: atomic, so a running Tonelift is never half-overwritten
    local src=$1 dest=$2 mode=$3
    mkdir -p "$destdir$(dirname "$dest")"
    install -m "$mode" "$src" "$destdir$dest.new.$$"
    mv -f "$destdir$dest.new.$$" "$destdir$dest"
    new_files+=("$dest")
}

previous=""
if [ -f "$destdir$manifest" ]; then
    previous=$(sed -n 's/^# Tonelift //p' "$destdir$manifest" | head -1)
    echo "Upgrading Tonelift ${previous:-?} -> $version in $prefix"
else
    echo "Installing Tonelift $version in $prefix"
fi

put "$binary" "$bindir/tlift" 755
for doc in README.md CHANGELOG.md docs/USAGE.md docs/INSTALL.md docs/TROUBLESHOOTING.md docs/STATUS-BAR.md docs/RELEASE.md; do
    [ -f "$root/$doc" ] && put "$root/$doc" "$docdir/$(basename "$doc")" 644
done
[ -f "$root/LICENSE" ] && put "$root/LICENSE" "$licdir/LICENSE" 644
put "$here/uninstall.sh" "$datadir/uninstall.sh" 755
if [ "$service" = 1 ]; then
    unit_tmp=$(mktemp)
    sed -e "s|@BINDIR@|$bindir|g" -e "s|@DOCDIR@|$docdir|g" "$template" > "$unit_tmp"
    put "$unit_tmp" "$unitdir/tonelift.service" 644
    rm -f "$unit_tmp"
fi

# Files the previous version installed that this one does not: remove them.
if [ -f "$destdir$manifest" ]; then
    while IFS= read -r old; do
        case "$old" in ''|'#'*) continue ;; esac
        keep=0
        for f in "${new_files[@]}"; do [ "$f" = "$old" ] && keep=1; done
        if [ "$keep" = 0 ]; then
            if removable "$old"; then rm -f "$destdir$old"; else echo "  kept $old (outside the installation)"; fi
        fi
    done < "$destdir$manifest"
fi
mkdir -p "$destdir$datadir"
{
    echo "# Tonelift $version"
    echo "# prefix $prefix"
    echo "# unitdir $unitdir"
    printf '%s\n' "${new_files[@]}" "$manifest"
} > "$destdir$manifest"

echo "  binary   $bindir/tlift"
[ "$service" = 1 ] && echo "  service  $unitdir/tonelift.service (not enabled)"
echo "  docs     $docdir"
echo "  uninstall: $datadir/uninstall.sh --prefix $prefix"
echo "Your settings and presets (${XDG_CONFIG_HOME:-$HOME/.config}/tonelift) were not touched."

[ -n "$destdir" ] && exit 0

# ---- after installing on this system -------------------------------------------------
case ":$PATH:" in
    *":$bindir:"*) ;;
    *) echo "Note: $bindir is not in your PATH; add it, or run $bindir/tlift." ;;
esac

have_systemctl=0
command -v systemctl >/dev/null && systemctl --user show-environment >/dev/null 2>&1 && have_systemctl=1
service_enabled=0
if [ "$have_systemctl" = 1 ] && systemctl --user is-enabled --quiet tonelift.service 2>/dev/null; then
    service_enabled=1
fi
if [ "$service" = 1 ] && [ "$have_systemctl" = 1 ] && { [ "$enable" = 1 ] || [ "$service_enabled" = 1 ]; }; then
    systemctl --user daemon-reload
fi

if [ "$enable" = 1 ]; then
    [ "$have_systemctl" = 1 ] || die "systemd user services are not available here"
    if "$bindir/tlift" status --json 2>/dev/null | grep -q '"systemd":false'; then
        echo "Stopping the Tonelift that is running outside systemd..."
        "$bindir/tlift" stop
    fi
    systemctl --user enable --now tonelift.service
    echo "Tonelift's service is enabled and running; system audio now goes through Tonelift."
elif [ "$service" = 1 ] && [ "$service_enabled" = 0 ]; then
    echo "To start Tonelift with your session: systemctl --user enable --now tonelift"
fi

# A running daemon keeps the old version until it restarts; restarting is left to you
# because it briefly hands audio back to the device.
if [ -n "$previous" ] && "$bindir/tlift" status --json >/dev/null 2>&1; then
    if [ "$service_enabled" = 1 ]; then
        echo "Tonelift is running the old version: systemctl --user restart tonelift"
    else
        echo "Tonelift is running the old version: tlift restart"
    fi
fi
