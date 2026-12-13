#!/usr/bin/env bash
# Smoke test against `docker compose -f deploy/docker-compose.yml up -d` (gateway on 8080/9090).
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
G=${G:-http://127.0.0.1:8080} A=${A:-http://127.0.0.1:9090}
FAIL=0
ok()  { echo "PASS  $*"; }
bad() { echo "FAIL  $*"; FAIL=1; }
code() { curl -s -o /dev/null -w '%{http_code}' --max-time 10 "$@"; }
for _ in $(seq 60); do [ "$(code "$A/healthz")" = 200 ] && break; sleep 1; done
sleep 7   # first active health checks
seen=$(for _ in $(seq 6); do curl -s --max-time 5 "$G/web/x"; done | sort -u | tr '\n' ' ')
[[ "$seen" == *"http-1:"* && "$seen" == *"http-2:"* ]] && ok "/web round-robin ($seen)" || bad "/web round-robin: $seen"
[ "$(code "$G/secure/a")" = 401 ] && ok "/secure without key -> 401" || bad "/secure without key"
[ "$(code -H 'x-api-key: demo-key' "$G/secure/a")" = 200 ] && ok "/secure with key -> 200" || bad "/secure with key"
out=$(python3 -I "$HERE/ws_echo.py" 127.0.0.1 "${G##*:}" /ws hello 2>&1) && ok "/ws echo ($out)" || bad "/ws: $out"
n=$(curl -sN --max-time 15 "$G/sse" | grep -c '^data:')
[ "$n" = 5 ] && ok "/sse 5 events" || bad "/sse events=$n"
[ "$(code "$A/metrics")" = 200 ] && curl -s "$A/metrics" | grep -q '^gateway_requests_total' && ok "metrics on 9090" || bad "metrics"
exit $FAIL
