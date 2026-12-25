#!/usr/bin/env bash
# Checks that the application works in its container, that deploy/update.sh
# updates, and that it goes back when the new version refuses the database, or
# raises it and does not start, or just does not start. Everything runs beside
# an installation, under names of its own.
#
#   scripts/update-test.sh [image]
set -euo pipefail
image=${1:-tsukai:latest}
here=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
export COMPOSE_PROJECT_NAME=tsukai-update-$$ TSUKAI_PORT=0 TSUKAI_PATIENCE=45
registry=$COMPOSE_PROJECT_NAME-registry
finish() {
  (cd "$work/deploy" && docker compose down -v -t 1) >/dev/null 2>&1 || true
  docker rm -fv "$registry" >/dev/null 2>&1 || true
  [ -z "${TSUKAI_IMAGES:-}" ] || docker images --format '{{.Repository}}:{{.Tag}}' "$TSUKAI_IMAGES" | xargs -r docker rmi >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap finish EXIT
fail() { echo "FAILED: $1"; cat "$work/log"; exit 1; }

docker run -d --name "$registry" -p 127.0.0.1::5000 registry:2 >/dev/null
TSUKAI_IMAGES=$(docker port "$registry" 5000)/tsukai
export TSUKAI_IMAGES

release() {
  docker tag "$1" "$TSUKAI_IMAGES:$2"
  docker push -q "$TSUKAI_IMAGES:$2" >/dev/null
}
# A version that answers `database` with $2 and then does not start.
broken() {
  mkdir "$work/$1"
  cat > "$work/$1/tsukai" <<SH
#!/bin/sh
case \$1 in
  database) $2 ;;
  engine) trap 'exit 0' TERM; sleep 600 & wait ;;
  healthcheck) [ "\$2" = --engine ] ;;
  *) echo "broken on purpose"; exit 1 ;;
esac
SH
  chmod 755 "$work/$1/tsukai"
  printf 'FROM alpine:3\nCOPY tsukai /usr/local/bin/tsukai\nUSER 65532\nENTRYPOINT ["/usr/local/bin/tsukai"]\n' > "$work/$1/Dockerfile"
  docker build -q -t "$TSUKAI_IMAGES:$1" "$work/$1" >/dev/null
  docker push -q "$TSUKAI_IMAGES:$1" >/dev/null
}
release "$image" 1.0.0
release "$image" 1.0.1
real=$(docker run --rm "$image" --version | cut -d' ' -f2)
release "$image" latest
junk='echo junk > /data/tsukai.db; echo junk > /data/tsukai.db-wal'
broken 2.0.0 "$junk; exit 1"
broken 2.0.1 "$junk; echo 'schema raised from 1 to 2'"
broken 2.0.2 "echo 'schema 2, as before'"

mkdir "$work/deploy" "$work/deploy/secrets"
cp "$here/deploy/compose.yaml" "$here/deploy/update.sh" "$work/deploy"
cd "$work/deploy"
echo "TSUKAI_IMAGE=$TSUKAI_IMAGES:1.0.0" > .env
head -c 32 /dev/urandom | base64 > secrets/session_key
touch secrets/smtp_password secrets/wireguard_key
printf '[paths]\nsession_key = "/run/secrets/session_key"\n[web]\nlisten = "0.0.0.0:8486"\n[engine]\ndevice = "lo"\n' > tsukai.toml
chmod 644 tsukai.toml secrets/*
# In place of the VPN a network that holds nothing but itself.
cat > compose.override.yaml <<'YAML'
x-soon: &soon { interval: 2s, start_period: 5s, retries: 2 }
services:
  vpn:
    image: alpine:3
    init: true
    network_mode: none
    command: [sleep, "3600"]
    devices: !reset []
    environment: !reset {}
    secrets: !reset []
    healthcheck: { test: [CMD, "true"], interval: 1s }
  engine: { healthcheck: *soon }
  app: { healthcheck: *soon }
YAML
docker compose up -d --wait --wait-timeout 90 > "$work/log" 2>&1 || { docker compose logs >> "$work/log" 2>&1; fail "the first start"; }

# The container can write nowhere but to its volumes, and a copy of
# the database that is to leave the machine has to do with that.
echo "0. A copy of the database can be taken away."
code=$(docker compose logs app 2>&1 | grep -o 'Setup code: [^ ]*' | tail -1 | cut -d' ' -f3)
site=http://$(docker compose port app 8486)
ask=(curl -sS --fail-with-body -b "$work/cookies" -c "$work/cookies" -H "Origin: $site" -H 'Content-Type: application/json')
"${ask[@]}" -d "{\"code\":\"$code\",\"password\":\"only-for-this-test\"}" "$site/api/setup" >> "$work/log" 2>&1 || fail "the setup"
# SQLite only needs room for temporary files once a database is no longer small.
for id in 1 2 3 4 5 6; do
  { printf '{"kind":"anime","title":"'; head -c 1500000 /dev/zero | tr '\0' x; printf '","format":null,"meta":{"anilist_id":%s,"titles":[]}}' "$id"; } > "$work/title"
  "${ask[@]}" -d "@$work/title" "$site/api/saved" >> "$work/log" 2>&1 || fail "filling the database"
done
"${ask[@]}" -o "$work/copy.db" "$site/api/backup" >> "$work/log" 2>&1 || { cat "$work/copy.db" >> "$work/log"; fail "the copy"; }
[ "$(head -c 15 "$work/copy.db")" = "SQLite format 3" ] || fail "the copy is no database"

runs() {
  grep -qx "TSUKAI_IMAGE=$TSUKAI_IMAGES:$1" .env || fail ".env does not name $1"
  for service in app engine; do
    [ "$(docker inspect -f '{{.Config.Image}} {{.State.Health.Status}}' "$(docker compose ps -q $service)")" = "$TSUKAI_IMAGES:$1 healthy" ] || fail "$service does not run $1"
  done
  docker compose exec -T app tsukai database < /dev/null > /dev/null 2>> "$work/log" || fail "the database is not sound"
}
goes_back() {
  ! ./update.sh "$1" > "$work/log" 2>&1 || fail "$1 counts as an update"
  grep -q "$2" "$work/log" || fail "it does not say: $2"
  runs 1.0.1
}

echo "1. An update to a named version."
./update.sh 1.0.1 > "$work/log" 2>&1 || fail "the update"
runs 1.0.1
echo "2. The new version refuses the database."
goes_back 2.0.0 "The database is the one from before"
echo "3. The new version raises the database and does not start."
goes_back 2.0.1 "The database is the one from before"
echo "4. The new version leaves the database alone and does not start."
goes_back 2.0.2 "The database was left as it is"
echo "5. An update to the latest version, twice."
./update.sh > "$work/log" 2>&1 || fail "the update"
runs "$real"
./update.sh > "$work/log" 2>&1 || fail "the second update"
grep -q "runs already" "$work/log" || fail "it updates to what runs already"
[ "$(ls backup | wc -l)" = 2 ] || fail "not two backups: $(ls backup)"
[ -z "$(find backup -type f -perm /077)" ] || fail "others can read the backups"
echo "All fine."
