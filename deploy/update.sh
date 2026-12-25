#!/usr/bin/env bash
# Updates Tsukai, and puts everything back when that does not work out.
#
#   ./update.sh [--now] [version]
#
# Without a version it takes the latest one. It stops when something is being
# uploaded, unless --now is given: the upload then begins again afterwards.
set -euo pipefail

images=${TSUKAI_IMAGES:-ghcr.io/narrrl/tsukai}
patience=${TSUKAI_PATIENCE:-300}
# The one in .env counts, and this script changes it.
unset TSUKAI_IMAGE
backup=
old=
stage=untouched

fail() { echo "$*" >&2; exit 1; }
bare() { docker run --rm --network none "$1" --version | cut -d' ' -f2; }
container() { docker compose ps -aq app; }

use() {
  if grep -qs '^TSUKAI_IMAGE=' .env; then
    sed -i "s|^TSUKAI_IMAGE=.*|TSUKAI_IMAGE=$1|" .env
  else
    printf '\nTSUKAI_IMAGE=%s\n' "$1" >> .env
  fi
}

save() {
  mkdir -p -m 700 backup
  backup=backup/data-before-$1-$(date +%Y%m%d-%H%M%S).tar.gz
  (umask 077 && docker cp "$(container):/data/." - | gzip > "$backup.part")
  tar -tzf "$backup.part" | grep -xc '\(\./\)\?tsukai\.db' >/dev/null || fail "The backup holds no database."
  mv "$backup.part" "$backup"
}

restore() {
  local empty
  empty=$(mktemp -d)
  # What the new version had not yet written into its database must not end up
  # in the old one.
  touch "$empty/tsukai.db-wal" "$empty/tsukai.db-shm"
  tar -C "$empty" --owner=65532 --group=65532 --mode=600 -c tsukai.db-wal tsukai.db-shm \
    | docker cp - "$(container):/data" \
    && gunzip -c "$backup" | docker cp - "$(container):/data"
  local result=$?
  rm -rf "$empty"
  return $result
}

undo() {
  trap - EXIT
  set +e
  [ "$stage" = untouched ] && exit 1
  echo "That did not work. Going back to $old." >&2
  docker compose logs --no-log-prefix --tail 15 app >&2
  docker compose stop app
  use "$old"
  if [ "$stage" = changed ]; then
    # Its container, not yet started.
    docker compose up --no-start --no-deps app && restore \
      || fail "The database could not be put back. It is in $backup, and nothing runs."
    echo "The database is the one from before." >&2
  else
    echo "The database was left as it is." >&2
  fi
  docker compose up -d --wait --wait-timeout "$patience" \
    || fail "$old does not run either. See: docker compose logs"
  echo "$old runs again." >&2
  exit 1
}

main() {
  local now= version= new image jobs report
  for argument in "$@"; do
    case $argument in
      --now) now=1 ;;
      [0-9]*.[0-9]*.[0-9]*) version=$argument ;;
      *) fail "Usage: ./update.sh [--now] [version]" ;;
    esac
  done
  [ -n "$(container)" ] || fail "Tsukai was not started here yet. Use: docker compose up -d"
  image=$(docker inspect -f '{{.Image}}' "$(container)")
  old=$(docker inspect -f '{{.Config.Image}}' "$(container)")
  # That name is about to mean another image.
  if [ "$old" = "$images:latest" ]; then
    old=$images:$(bare "$image")
    docker tag "$image" "$old"
  fi

  # While the old version still runs.
  docker pull "$images:${version:-latest}"
  if [ -z "$version" ]; then
    version=$(bare "$images:latest")
    docker tag "$images:latest" "$images:$version"
  fi
  new=$images:$version
  if [ "$old" = "$new" ] && [ "$image" = "$(docker image inspect -f '{{.Id}}' "$new")" ]; then
    use "$new"
    echo "Tsukai $version runs already."
    exit
  fi

  if [ -z "$now" ] && [ -n "$(docker compose ps -q --status running app)" ]; then
    jobs=$(docker compose exec -T app /usr/local/bin/tsukai status)
    if grep '^uploading ' <<< "$jobs"; then
      fail "This is being uploaded. Try again later, or use --now."
    fi
  fi

  trap undo EXIT
  stage=stopped
  docker compose stop app
  save "$version"
  stage=changed
  report=$(TSUKAI_IMAGE=$new docker compose run --rm --no-deps -T app database)
  echo "$report"
  # The old version can go on with it. Its session may be renewed from here on,
  # and the copy would not know.
  [[ $report == *", as before"* ]] && stage=stopped
  use "$new"
  docker compose up -d --wait --wait-timeout "$patience"
  trap - EXIT

  # The two latest backups, this image and the one before it stay.
  ls -t backup/data-before-*.tar.gz | tail -n +3 | xargs -r rm -f --
  docker images --format '{{.Repository}}:{{.Tag}}' "$images" \
    | grep -vxF -e "$new" -e "$old" -e "$images:latest" -e "$images:<none>" \
    | xargs -r docker rmi >/dev/null || true
  echo "Tsukai $version runs. The database from before is in $backup."
}

cd "$(dirname "$0")"
# Docker would read on in whatever this script is given.
main "$@" < /dev/null
