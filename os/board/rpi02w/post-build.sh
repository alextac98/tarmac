#!/bin/sh
# Buildroot post-build hook for Tarmac (Raspberry Pi Zero 2 W).
set -eu

TARGET_DIR=$(CDPATH= cd -- "${1:?missing target directory}" && pwd -P)
[ "$TARGET_DIR" != / ] && [ -x "$TARGET_DIR/etc/init.d/S10generation" ] || {
 echo "Expected a Buildroot target with the Tarmac overlay" >&2
 exit 1
}
REPO_ROOT=$(CDPATH= cd -- "$BR2_EXTERNAL_CARFLUXOID_PATH/.." && pwd)
BINS="$REPO_ROOT/local/raspberrypi"
BASE="$TARGET_DIR/usr/share/carfluxoid"
CONF="$TARGET_DIR/etc/tarmac"

# Remove superseded init scripts and legacy installers, including leftovers
# in an incremental Buildroot output tree. /opt is no longer a writable overlay.
cd "$TARGET_DIR"
rm -f etc/init.d/S40network etc/init.d/S80dnsmasq etc/init.d/S50hostapd etc/init.d/S50avahi-daemon \
      etc/init.d/S30dbus etc/init.d/S30dbus-daemon etc/init.d/S40bluetoothd \
      etc/init.d/S50dropbear etc/init.d/S50crond usr/sbin/carfluxoid-ota-apply \
      usr/sbin/carfluxoid-os-update
rm -rf opt/carfluxoid "$BASE"
install -d -m 755 "$BASE/bin" "$BASE/assets" "$CONF" opt data mnt/boot
ln -s /usr/share/carfluxoid opt/carfluxoid
ln -sf /usr/sbin/carfluxoid-start-ap "$BASE/bin/start-ap-trial.sh"
install -m 644 "$REPO_ROOT/assets/mire.h264" "$BASE/assets/mire.h264"
install -m 644 "$REPO_ROOT/assets/waiting"/attente-*.h264 "$BASE/assets/"
install -m 644 "$REPO_ROOT/VERSION" "$CONF/version"
rm -f "$CONF/release.pub"
if [ -e "$BINS/release.pub" ]; then
 # Some OpenSSL versions silently derive a public key from a private input.
 # Refuse that mistake and re-encode only the verified public component.
 if grep -q 'PRIVATE KEY' "$BINS/release.pub" ||
    ! openssl pkey -pubin -in "$BINS/release.pub" -noout -text | grep -q '^ED25519 Public-Key:'; then
  echo 'Expected an Ed25519 public key in release.pub' >&2
  exit 1
 fi
 openssl pkey -pubin -pubout -in "$BINS/release.pub" -out "$CONF/release.pub"
fi
if [ -e "$BINS/release.sequence" ]; then
 sequence=$(cat "$BINS/release.sequence")
 case "$sequence" in
  ''|*[!0-9]*) echo 'Expected a decimal release.sequence' >&2; exit 1 ;;
 esac
 printf '%s\n' "$sequence" > "$CONF/sequence"
else
 printf '0\n' > "$CONF/sequence"
fi

for app in aa-phone catplay-aa-rx tarmac-dashboard tarmac-settings tarmac-supervisor; do
 [ -x "$BINS/$app" ] || { echo "Missing $BINS/$app — run 'make build' first" >&2; exit 1; }
 if [ "$app" = tarmac-supervisor ]; then
  dest=usr/sbin/$app
 else
  dest=$BASE/bin/$app
 fi
 install -m 755 "$BINS/$app" "$dest"
 readelf -h "$dest" | grep -q 'Machine:.*AArch64' || { echo "Wrong target for $app" >&2; exit 1; }
 for lib in $(readelf -d "$dest" | sed -n 's/.*Shared library: \[\(.*\)\]/\1/p'); do
  if [ ! -e "lib/$lib" ] && [ ! -e "usr/lib/$lib" ] && [ ! -e "lib64/$lib" ] && [ ! -e "usr/lib64/$lib" ]; then
   echo "ERROR: missing shared library $lib required by $app" >&2
   exit 1
  fi
 done
done
chmod 755 etc/init.d/S* usr/sbin/carfluxoid-* usr/sbin/tarmac-*

# A minimal image can link the apps while omitting the tools needed to
# restore the hotspot. Check the final target, including BusyBox symlinks.
for tool in usr/bin/curl usr/bin/ffmpeg usr/bin/flock usr/bin/setsid \
            usr/sbin/hostapd usr/sbin/dnsmasq usr/sbin/avahi-daemon usr/sbin/iw usr/sbin/nft \
            usr/sbin/wpa_supplicant usr/sbin/wpa_cli sbin/ip sbin/udhcpc \
            sbin/e2fsck sbin/sysctl; do
 [ -x "$tool" ] || { echo "Missing required device tool: $tool" >&2; exit 1; }
done
[ -s etc/ssl/certs/ca-certificates.crt ] || { echo 'Missing HTTPS trust store' >&2; exit 1; }
grep -qx 'allow-interfaces=wlan0' etc/avahi/avahi-daemon.conf || {
 echo 'Missing hotspot-only mDNS configuration' >&2
 exit 1
}

# Keep user data out of SquashFS. The DHCP hook writes an ephemeral resolver.
mkdir -p var/lib root
rm -rf var/lib/carfluxoid var/lib/bluetooth etc/dropbear root/.ssh
ln -s /data var/lib/carfluxoid
ln -s /data/bluetooth var/lib/bluetooth
ln -s /data/dropbear etc/dropbear
ln -s /data/dropbear root/.ssh
ln -sf /run/resolv.conf etc/resolv.conf

# Verify kmod/libkmod supports .ko.xz when kernel modules are XZ-compressed
if find lib/modules -name '*.ko.xz' | grep -q .; then
 if ! readelf -d usr/bin/kmod usr/lib/libkmod.so* 2>/dev/null | grep -q 'liblzma\.so'; then
  echo "ERROR: kernel modules are .ko.xz but kmod lacks liblzma" >&2
  exit 1
 fi
fi

echo "Tarmac post-build verified: ARM64 binaries, shared libraries and kmod XZ support."
