#!/usr/bin/env bash
# Checks that the engine reaches the network through its VPN device and nothing
# else, without needing a VPN: `tun0` is a dummy that swallows every packet, so
# whatever shows up on `eth0` went around it.
#
#   scripts/leak-test.sh [image]
set -euo pipefail
image=${1:-tsukai:latest}
run=tsukai-leak-$$
trap 'docker rm -f "$run-engine" "$run-net" >/dev/null 2>&1; rm -rf "$conf"' EXIT
conf=$(mktemp -d)
chmod 755 "$conf"
cat > "$conf/tsukai.toml" <<'TOML'
[engine]
device = "tun0"
TOML
fail() { echo "FAILED: $1"; docker logs "$run-engine" 2>&1 | tail -20; exit 1; }
leaked() {
  docker exec "$run-net" sh -c 'ip -4 -o addr show eth0; head -40 /eth0.txt'
  fail "$1"
}
engine() {
  docker run -d --name "$run-engine" --network "container:$run-net" --read-only --cap-drop ALL \
    --security-opt no-new-privileges --tmpfs /run/tsukai:uid=65532 --tmpfs /engine:uid=65532 \
    --tmpfs /downloads:uid=65532 -v "$conf/tsukai.toml:/etc/tsukai/tsukai.toml:ro" "$image" engine >/dev/null
}

docker run -d --name "$run-net" --cap-add NET_ADMIN --cap-add NET_RAW alpine:3 sleep 600 >/dev/null
docker exec "$run-net" apk add -q tcpdump iproute2

echo "1. Without tun0 the engine opens nothing."
engine
sleep 8
[ -z "$(docker exec "$run-net" ss -Htunlp | grep -v 127.0.0.11)" ] || fail "it listens without the device"
docker rm -f "$run-engine" >/dev/null

echo "2. With tun0 every packet to a peer goes there."
docker exec "$run-net" sh -c 'ip link add tun0 type dummy && ip addr add 10.2.0.2/32 dev tun0 && ip link set tun0 up && ip route add 0.0.0.0/1 dev tun0 && ip route add 128.0.0.0/1 dev tun0'
# Only what is sent from here: the host announces itself to every container.
docker exec -d "$run-net" sh -c 'tcpdump -Q out -lni eth0 "ip and not port 53" >> /eth0.txt 2>/dev/null'
docker exec -d "$run-net" sh -c 'tcpdump -lni tun0 > /tun0.txt 2>/dev/null'
sleep 2
# A packet that does go around it has to be seen, or the count says nothing.
docker exec "$run-net" sh -c 'echo | nc -u -w 1 "$(ip route show default dev eth0 | cut -d" " -f3)" 9 || true'
sleep 1
[ "$(docker exec "$run-net" sh -c 'wc -l < /eth0.txt')" -gt 0 ] || fail "a leak would not be noticed"
docker exec "$run-net" sh -c ': > /eth0.txt'
engine
sleep 25
docker exec "$run-engine" tsukai healthcheck --engine || fail "it is not ready"
outside=$(docker exec "$run-net" sh -c 'wc -l < /eth0.txt')
inside=$(docker exec "$run-net" sh -c 'wc -l < /tun0.txt')
echo "   on tun0: $inside packets, around it: $outside"
[ "$inside" -gt 0 ] || fail "nothing was sent at all, so this proves nothing"
[ "$outside" -eq 0 ] || leaked "packets went around the device"

echo "3. When the routes point away from tun0, still nothing goes around it."
docker exec "$run-net" sh -c 'ip route del 0.0.0.0/1 dev tun0; ip route del 128.0.0.0/1 dev tun0'
sleep 15
outside=$(docker exec "$run-net" sh -c 'wc -l < /eth0.txt')
[ "$outside" -eq 0 ] || leaked "$outside packets went around the device"

ended() {
  for _ in $(seq 90); do
    [ "$(docker inspect -f '{{.State.Running}}' "$run-engine")" = false ] && return
    sleep 1
  done
  fail "$1"
}

# With a restart policy, ending is what brings the engine back to a working VPN.
echo "4. When the VPN's container dies and leaves tun0 behind, the engine ends."
docker kill "$run-net" >/dev/null
ended "it stays in a network that leads nowhere"
echo "All fine."
