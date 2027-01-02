#!/bin/busybox sh
# PID 1 in the private, diskless edge test VM. Never execute on the runner.
set -eu
[ "$$" = 1 ] && [ -f /orion-test-image ] || exit 1
/bin/busybox mount -t proc proc /proc
/bin/busybox --install -s /bin
export PATH=/bin
echo ORION_BOOT_proc
mount -t devtmpfs devtmpfs /dev
mount -t sysfs sysfs /sys
exec </dev/ttyS0 >/dev/ttyS0 2>&1
stty -echo
echo ORION_BOOT_devices
for module in /modules/*.ko; do
    if [ -f "$module" ]; then insmod "$module"; fi
done
echo ORION_BOOT_drivers
ip link set eth0 up
ip addr add 10.77.0.2/30 dev eth0
routes=$(ip route show)
case "$routes" in *default*) exit 1;; esac
echo ORION_BOOT_network
mkdir /run/orion-edge /run/orion-edge-admin
chown 60976:60977 /run/orion-edge
chown 60976:60974 /run/orion-edge-admin
chmod 2750 /run/orion-edge /run/orion-edge-admin
chown -R 60976:60976 /run/orion-flash-config/tls
echo ORION_BOOT_edge
/setpriv --reuid=60976 --regid=60976 --clear-groups --no-new-privs /edge qualify-remote 10.77.0.1:9443 10.77.0.2:9444 </dev/null &
edge=$!
while [ ! -S /run/orion-edge/exec.sock ]; do kill -0 "$edge"; sleep 0.05; done
echo "ORION_REMOTE_READY $(cat /proc/sys/kernel/random/boot_id)"
read -r action
[ "$action" = stop ]
kill "$edge"
wait "$edge" || [ "$?" = 143 ]
echo ORION_REMOTE_STOPPED
reboot -f
