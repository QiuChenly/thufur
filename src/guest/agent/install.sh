#!/bin/sh
# Installs Thufur Tools in a Linux guest from the root of the Thufur Tools
# image, where the agents wait in linux/ARCH:
#   ./install.sh            installs, or upgrades, starts them and ejects
#                           the image
#   ./install.sh uninstall  removes them
# Run by a user, it asks for an administrator: through sudo in a terminal,
# else through polkit's dialog, as from a file manager or GNOME's autorun.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
# Says the message KEY, with ARGUMENT for its %s, in the user's language as
# the agent chooses it. script/build-tools-image puts the messages in from
# the agent's Localizable.xcstrings.
say() {
    case ${LC_ALL:-${LC_MESSAGES:-${LANG:-}}} in
    zh_TW* | zh_HK* | zh_MO* | zh_Hant* | zh-Hant*) language=zh-Hant ;;
    zh*) language=zh-Hans ;;
    ja*) language=ja ;;
    *) language=en ;;
    esac
    case $language.$1 in
    # Messages
    *) format=$1 ;;
    esac
    # shellcheck disable=SC2059 # The format is the message.
    printf "$format\n" "${2-}" >&2
}
if [ "$(id -u)" -ne 0 ]; then
    if [ -t 0 ] && command -v sudo >/dev/null 2>&1; then
        exec sudo /bin/sh "$here/install.sh" "$@"
    elif command -v pkexec >/dev/null 2>&1; then
        exec pkexec /bin/sh "$here/install.sh" "$@"
    fi
    say needsAdministrator
    exit 1
fi
case $(uname -m) in
aarch64 | arm64) arch=aarch64 ;;
x86_64 | amd64) arch=x86_64 ;;
*)
    say unsupportedArchitecture "$(uname -m)"
    exit 1
    ;;
esac
# The image's files may not be executable where it is mounted.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$here/linux/$arch/thufur-agent" "$work/thufur-agent"
chmod 755 "$work/thufur-agent"
"$work/thufur-agent" "${1:-install}"
# As on Windows, an install ejects the image once this script has ended and
# no longer holds it, from a process of its own, which leaves the image first,
# as a file manager or autorun starts the script there. A terminal still in
# the image keeps it.
if [ "${1:-install}" = install ]; then
    device=$(findmnt -n -o SOURCE --target "$here" 2>/dev/null || true)
    case $device in
    /dev/sr*) setsid sh -c 'cd / && sleep 2 && eject "$1"' sh "$device" </dev/null >/dev/null 2>&1 & ;;
    esac
fi
