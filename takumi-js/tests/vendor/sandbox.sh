set -eu
v=takumi-js/tests/vendor
sandbox=(docker run --rm -i --network=none --read-only --cap-drop=ALL --security-opt=no-new-privileges
  --user="$(id -u)" -v "$PWD:/app:ro" -w /app)
if [ "$#" = 1 ]; then
  exec "${sandbox[@]}" --pids-limit=64 --memory=512m --tmpfs=/tmp:size=64m \
    -v "$1:/app/$v/input:ro" vendor timeout -s KILL 20 bun --no-install "$v/record.ts"
fi
exec "${sandbox[@]}" --pids-limit=256 --memory=4g --tmpfs=/tmp:size=512m \
  -v "$RUNNER_TEMP/release:/release:ro" -v "$RUNNER_TEMP/report:/out" vendor \
  bash -c 'status=0
    bun takumi-js/tests/vendor/compare.ts || status=1
    bun test --preload ./takumi-js/tests/vendor/long.ts takumi-js/tests/long-use || status=1
    exit $status'
