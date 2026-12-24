#!/usr/bin/env bash
# Builds the Raspberry Pi image (ADR 0002): a pinned DietPi with Tailscale and Pilot, nothing else.
#
#   sudo deploy/pi/build.sh <RPi234|RPi5> <pilot binary, arm64> <out dir>
#
# Needs: an x86-64 or arm64 Linux host with qemu-user-static registered for arm64 (binfmt, F flag), parted, e2fsprogs, zerofree, xz.
# Writes waypoint-pi-<board>.img.gz and its manifest (split.py) to <out dir>.
set -euo pipefail

board=$1 pilot=$(realpath "$2") out=$(realpath "$3")
here=$(dirname "$(realpath "$0")")

DIETPI=https://dietpi.com/downloads/images
TAILSCALE_VERSION=1.106.4
declare -A DIETPI_SHA256=(
  [RPi234]=eb60e9b6afe90ee1173ed03cd9115c09da93b902a846d1ee25366f37ade56779
  [RPi5]=7ddad0940dcfbf123db52a80797f8055c7c92073b0c8cabc395e1ab6ebb6cd23
)
[ -n "${DIETPI_SHA256[$board]:-}" ] || { echo "unknown board $board" >&2; exit 1; }
# Room for Tailscale and Pilot; DietPi grows the root partition to the card on first boot.
GROW=256M
# One sector: a file that small always lies whole in the image, whatever the FAT's cluster size. Enough for a Wi-Fi entry or a key.
PLACEHOLDER=512

work=$(mktemp -d)
root=$work/root
cleanup() {
  if mountpoint -q "$root"; then umount -R "$root"; fi
  for l in ${boot_loop:-} ${root_loop:-}; do losetup -d "$l"; done
  boot_loop= root_loop=
}
# Each partition as its own loop device, at its offset: needs no udev to make partition nodes, so it runs in a container too.
attach() {
  local start size
  read -r start size < <(sfdisk -d "$img" | sed -n "s|^$img$1 : start= *\([0-9]*\), size= *\([0-9]*\).*|\1 \2|p")
  losetup -f --show -o $((start * 512)) --sizelimit $((size * 512)) "$img"
}
trap cleanup EXIT

image=DietPi_$board-ARMv8-Trixie.img
curl -fsSL "$DIETPI/$image.xz" -o "$work/$image.xz"
echo "${DIETPI_SHA256[$board]}  $work/$image.xz" | sha256sum -c -
xz -d "$work/$image.xz"
img=$work/$image

truncate -s +$GROW "$img"
parted -s "$img" resizepart 2 100%
boot_loop=$(attach 1) root_loop=$(attach 2)
e2fsck -fy "$root_loop" || [ $? -le 1 ]
resize2fs "$root_loop"

mkdir -p "$root"
mount "$root_loop" "$root"
bootdir=$(awk '$3 == "vfat" {print $2; exit}' "$root/etc/fstab")
mount "$boot_loop" "$root$bootdir"
for m in proc sys dev dev/pts; do mount --bind "/$m" "$root/$m"; done
in_root() { chroot "$root" "$@"; }

# Tailscale's static release, with its own unit.
curl -fsSL "https://pkgs.tailscale.com/stable/tailscale_${TAILSCALE_VERSION}_arm64.tgz" | tar -xz -C "$work"
ts=$work/tailscale_${TAILSCALE_VERSION}_arm64
install -m 755 "$ts/tailscale" "$root/usr/bin/tailscale"
install -m 755 "$ts/tailscaled" "$root/usr/sbin/tailscaled"
install -m 644 "$ts/systemd/tailscaled.service" "$root/etc/systemd/system/tailscaled.service"
install -m 644 "$ts/systemd/tailscaled.defaults" "$root/etc/default/tailscaled"

install -m 755 "$pilot" "$root/usr/local/bin/pilot"
in_root useradd --system --no-create-home --shell /usr/sbin/nologin pilot
cp -R "$here/rootfs/." "$root/"
in_root systemctl enable tailscaled.service waypoint-firstboot.service

# DietPi's own first run: unattended, no SSH server, no survey, no update checks. The person never logs in. Each key must already be
# in DietPi's dietpi.txt (set_dietpi fails otherwise), so a renamed setting stops the build.
set_dietpi() { sed -i "s|^$1=.*|$1=$2|" "$root$bootdir/dietpi.txt"; grep -q "^$1=$2$" "$root$bootdir/dietpi.txt"; }
set_dietpi AUTO_SETUP_AUTOMATED 1
set_dietpi AUTO_SETUP_NET_WIFI_ENABLED 1
set_dietpi AUTO_SETUP_SSH_SERVER_INDEX 0
set_dietpi SURVEY_OPTED_IN 0
set_dietpi CONFIG_CHECK_DIETPI_UPDATES 0
set_dietpi CONFIG_CHECK_APT_UPDATES 0

# The personal files: fixed-size placeholders, random so each lies once in the image (split.py finds them by content). DietPi's own
# dietpi-wifi.txt is removed first, so the placeholder gets a fresh cluster.
for f in waypoint.txt dietpi-wifi.txt; do
  rm -f "$root$bootdir/$f"
  { printf '# placeholder '; head -c $PLACEHOLDER /dev/urandom | base64 -w0 | head -c $((PLACEHOLDER - 15)); printf '\n'; } \
    >"$work/$f"
  [ "$(stat -c %s "$work/$f")" -eq $PLACEHOLDER ]
  cp "$work/$f" "$root$bootdir/$f"
done

sync
cleanup
trap - EXIT
root_loop=$(attach 2)
zerofree "$root_loop"
losetup -d "$root_loop"

mkdir -p "$out"
python3 "$here/split.py" "$img" "$out/waypoint-pi-$board.img.gz" "$out/waypoint-pi-$board.json" \
  waypoint.txt="$work/waypoint.txt" dietpi-wifi.txt="$work/dietpi-wifi.txt"
rm -rf "$work"
