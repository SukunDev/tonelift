#!/usr/bin/env bash
# Uninstalls Tonelift.
#
#   ~/.local/share/tonelift/uninstall.sh
#   sudo /usr/local/share/tonelift/uninstall.sh --prefix /usr/local
#
# Options:
#   --prefix DIR   where Tonelift was installed (default: the folder this script was installed
#                  in, else ~/.local)
#   --purge        also delete your settings, presets and log (asks first)
#   --yes          do not ask (with --purge)
#
# It stops Tonelift first, so system audio goes straight back to your device, and disables the
# service if it is this installation's. Your settings and presets (~/.config/tonelift) are kept
# unless you pass --purge.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
prefix=""
purge=0
yes=0

die() { echo "uninstall.sh: $*" >&2; exit 1; }

while [ $# -gt 0 ]; do
    case "$1" in
        --prefix) prefix=${2:?--prefix needs a folder}; shift 2 ;;
        --prefix=*) prefix=${1#*=}; shift ;;
        --purge) purge=1; shift ;;
        --yes|-y) yes=1; shift ;;
        -h|--help) sed -n '2,16p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) die "unknown option $1 (see --help)" ;;
    esac
done
if [ -z "$prefix" ]; then
    # Installed as <prefix>/share/tonelift/uninstall.sh.
    if [ -f "$here/installed-files" ]; then prefix=$(cd "$here/../.." && pwd); else prefix="$HOME/.local"; fi
fi
prefix=${prefix%/}
manifest="$prefix/share/tonelift/installed-files"
[ -f "$manifest" ] || die "no Tonelift installation in $prefix ($manifest is missing)"
version=$(sed -n 's/^# Tonelift //p' "$manifest" | head -1)
unitdir=$(sed -n 's/^# unitdir //p' "$manifest" | head -1)
config="${TONELIFT_CONFIG_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/tonelift}"
state="${XDG_STATE_HOME:-$HOME/.local/state}/tonelift"
# Only files under the installation are ever removed, whatever the manifest says.
removable() {
    case "$1" in
        *'/../'*|*'/..') return 1 ;;
        "$config"|"$config"/*|"$state"|"$state"/*) return 1 ;;
        "$prefix"/*) return 0 ;;
        "$unitdir"/tonelift.service) [ -n "$unitdir" ] ;;
        *) return 1 ;;
    esac
}
echo "Uninstalling Tonelift ${version:-?} from $prefix"

# Stop the daemon first: it hands the default output back to the device.
tlift="$prefix/bin/tlift"
if [ -x "$tlift" ] && "$tlift" status --json >/dev/null 2>&1; then
    echo "Stopping Tonelift (audio goes straight to your device)..."
    "$tlift" stop || true
fi

# Disable the service only if systemd is using this installation's unit.
unit=$(grep '/systemd/user/tonelift.service$' "$manifest" || true)
if [ -n "$unit" ] && command -v systemctl >/dev/null && systemctl --user show-environment >/dev/null 2>&1; then
    in_use=$(systemctl --user show -p FragmentPath --value tonelift.service 2>/dev/null || true)
    if [ "$in_use" = "$unit" ]; then
        systemctl --user disable --now tonelift.service >/dev/null 2>&1 || true
        reload=1
    fi
fi

while IFS= read -r f; do
    case "$f" in ''|'#'*) continue ;; esac
    [ "$f" = "$manifest" ] && continue
    if removable "$f"; then rm -f "$f"; else echo "  kept $f (not part of the installation)"; fi
done < "$manifest"
rm -f "$manifest"
for d in "$prefix/share/doc/tonelift" "$prefix/share/licenses/tonelift" "$prefix/share/tonelift"; do
    rmdir "$d" 2>/dev/null || true
done
[ "${reload:-0}" = 1 ] && systemctl --user daemon-reload || true

if [ "$purge" = 1 ]; then
    if [ "$yes" = 0 ]; then
        printf 'Delete your tlift settings and presets in %s, and %s? [y/N] ' "$config" "$state"
        read -r answer || answer=""   # no terminal: the answer is no
        case "$answer" in y|Y|yes) ;; *) echo "Kept them."; purge=0 ;; esac
    fi
    case "$config" in /|"$HOME"|"$HOME/"|*'/..'*) die "refusing to delete $config" ;; esac
    if [ "$purge" = 1 ]; then
        rm -rf "$config" "$state"
        echo "Deleted $config and $state"
    fi
fi
echo "Tonelift is uninstalled."
if [ "$purge" = 0 ] && [ -d "$config" ]; then
    echo "Your settings and presets are still in $config (a reinstall picks them up)."
fi
