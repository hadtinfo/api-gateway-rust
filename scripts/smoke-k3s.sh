#!/usr/bin/env bash
# k3s smoke test. Deploys deploy/k3s into the CURRENT namespace of KUBECONFIG, runs the
# checks below and always deletes everything it created (label app.kubernetes.io/part-of=apigw-smoke).
# Prereq: images apigw/gateway:dev and apigw/upstream:dev present on the node (see README "k3s").
# Usage: KUBECONFIG=... scripts/smoke-k3s.sh      (env: GWP/ADP local ports, RELOAD_WAIT seconds)
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
K="kubectl --request-timeout=30s"
LABEL=app.kubernetes.io/part-of=apigw-smoke
GWP=${GWP:-18080} ADP=${ADP:-19090} RELOAD_WAIT=${RELOAD_WAIT:-180}
TMP=$(mktemp -d)
PASS=0 FAIL=0 PF_PID="" BG_PID=""
ok()   { echo "PASS  $*"; PASS=$((PASS+1)); }
bad()  { echo "FAIL  $*"; FAIL=$((FAIL+1)); }
code() { curl -s -o /dev/null -w '%{http_code}' --max-time 10 "$@"; }
cleanup() {
  [ -n "$BG_PID" ] && kill "$BG_PID" 2>/dev/null
  [ -n "$PF_PID" ] && kill "$PF_PID" 2>/dev/null
  echo "--- cleanup (label $LABEL)"
  $K delete deployment,service,configmap,pod -l "$LABEL" --wait=false 2>&1 | sed 's/^/    /'
  rm -rf "$TMP"
}
trap cleanup EXIT
port_forward() {
  [ -n "$PF_PID" ] && kill "$PF_PID" 2>/dev/null
  $K port-forward svc/gateway "$GWP:8080" "$ADP:9090" >"$TMP/pf.log" 2>&1 & PF_PID=$!
  for _ in $(seq 30); do [ "$(code "http://127.0.0.1:$ADP/healthz")" = 200 ] && return 0; sleep 1; done
  return 1
}
cfg_apply() { $K create configmap gateway-config --from-file=gateway.yaml="$1" --dry-run=client -o yaml \
  | $K label --local -f - "$LABEL" -o yaml | $K apply -f - >/dev/null; }

echo "--- preflight"
echo "    namespace: $($K config view --minify -o jsonpath='{..namespace}')"
[ "$($K auth can-i create deployments)" = yes ] || { echo "cannot create deployments in this namespace"; exit 1; }

echo "--- deploy"
$K apply -k "$REPO/deploy/k3s" >/dev/null || { echo "apply failed"; exit 1; }
$K rollout status deployment -l "$LABEL" --timeout=180s >/dev/null 2>&1 || true
for d in gateway echo-http-1 echo-http-2 echo-ws echo-sse; do
  $K rollout status deployment/$d --timeout=180s >/dev/null || { echo "deployment $d not ready"; $K describe pod -l app=$d | tail -15; exit 1; }
done
port_forward || { echo "gateway not reachable"; $K logs deploy/gateway | tail -20; exit 1; }
echo "    gateway ready"
sleep 6   # first active health check

echo "--- tests"
G="http://127.0.0.1:$GWP"
seen=$(for _ in $(seq 6); do curl -s --max-time 5 "$G/web/x"; done | sort -u | tr '\n' ' ')
[[ "$seen" == *"http-1:"* && "$seen" == *"http-2:"* ]] && ok "routing + round-robin ($seen)" || bad "round-robin, got: $seen"
[ "$(code "$G/nope")" = 404 ] && ok "unknown route -> 404" || bad "unknown route -> $(code "$G/nope")"
[ "$(code "$G/secure/a")" = 401 ] && ok "API key missing -> 401" || bad "API key missing"
[ "$(code -H 'x-api-key: wrong' "$G/secure/a")" = 401 ] && ok "API key wrong -> 401" || bad "API key wrong"
[ "$(code -H 'x-api-key: demo-key' "$G/secure/a")" = 200 ] && ok "API key valid -> 200" || bad "API key valid"
codes=$(seq 80 | xargs -P 16 -I{} curl -s -o /dev/null -w '%{http_code}\n' --max-time 10 "$G/web/rl" | sort | uniq -c | tr -s ' ' | tr '\n' ',')
[[ "$codes" == *" 429"* ]] && ok "rate limit -> 429 ($codes)" || bad "rate limit, codes: $codes"
[[ "$codes" == *" 5"[0-9][0-9]* ]] && bad "5xx during burst: $codes"
sleep 3
python3 -I "$HERE/ws_echo.py" 127.0.0.1 "$GWP" /ws hello-k3s >"$TMP/ws.out" 2>&1 && ok "WebSocket echo ($(cat "$TMP/ws.out"))" || bad "WebSocket: $(cat "$TMP/ws.out")"
start=$(date +%s.%N)
first=$(curl -sN --max-time 15 "$G/sse" | while IFS= read -r l; do [ -n "$l" ] && { date +%s.%N; break; }; done)
events=$(curl -sN --max-time 15 "$G/sse" | grep -c '^data:')
if [ -n "$first" ] && [ "$events" = 5 ] && awk "BEGIN{exit !($first-$start < 2.5)}"; then ok "SSE streamed 5 events, first after $(awk "BEGIN{printf \"%.2f\", $first-$start}")s"
else bad "SSE events=$events first=$first"; fi
m=$(curl -s "http://127.0.0.1:$ADP/metrics")
for n in gateway_requests_total gateway_rate_limited_total gateway_auth_failures_total gateway_upstream_healthy; do
  grep -q "^$n" <<<"$m" && ok "metrics has $n" || bad "metrics missing $n"
done

# hot reload through a ConfigMap update (kubelet sync takes up to ~60-90s) while SSE streams keep running
( while :; do n=$(curl -sN --max-time 15 "$G/sse" | grep -c '^data:'); echo "$n" >>"$TMP/sse.log"; done ) & BG_PID=$!
$K get cm gateway-config -o jsonpath='{.data.gateway\.yaml}' >"$TMP/orig.yaml"
sed 's#^routes:#routes:\n  - { name: v2, match: { path_prefix: /v2 }, upstream: web }#' "$TMP/orig.yaml" >"$TMP/v2.yaml"
cfg_apply "$TMP/v2.yaml"
t0=$(date +%s); got=""
for _ in $(seq $((RELOAD_WAIT/3))); do [ "$(code "$G/v2/x")" = 200 ] && { got=1; break; }; sleep 3; done
[ -n "$got" ] && ok "hot reload: /v2 live after $(( $(date +%s)-t0 ))s" || bad "hot reload: /v2 never became 200"
sleep 6; kill "$BG_PID" 2>/dev/null; wait "$BG_PID" 2>/dev/null; BG_PID=""
# the last (killed) iteration may be partial: ignore it
broken=$(head -n -1 "$TMP/sse.log" | grep -vc '^5$'); total=$(head -n -1 "$TMP/sse.log" | wc -l)
[ "$total" -gt 0 ] && [ "$broken" = 0 ] && ok "SSE streams unaffected by reload ($total complete streams)" || bad "SSE during reload: $broken of $total broken"
[ "$(code "$G/web/x")" = 200 ] && ok "existing route still 200 after reload" || bad "existing route after reload"

# invalid config keeps the previous one
printf 'routes: [this is: not valid\n' >"$TMP/bad.yaml"
cfg_apply "$TMP/bad.yaml"
t0=$(date +%s); got=""
for _ in $(seq $((RELOAD_WAIT/3))); do curl -s "http://127.0.0.1:$ADP/metrics" | grep -q 'gateway_config_reload_total{result="error"}' && { got=1; break; }; sleep 3; done
if [ -n "$got" ] && [ "$(code "$G/v2/x")" = 200 ]; then ok "invalid config rejected after $(( $(date +%s)-t0 ))s, previous config kept"
else bad "invalid config: error metric seen=${got:-no}, /v2 -> $(code "$G/v2/x")"; fi

# active health check ejects a dead backend
$K scale deployment/echo-http-2 --replicas=0 >/dev/null
sleep 15
res=$(for _ in $(seq 10); do o=$(curl -s -w '|%{http_code}' --max-time 5 "$G/web/hc"); echo "${o%%:*}|${o##*|}"; done | sort | uniq -c | tr -s ' ' | tr '\n' ',')
[[ "$res" != *http-2* && "$res" != *" 5"[0-9][0-9]* ]] && ok "dead backend removed by health check ($res)" || bad "health check: $res"

r=$($K get pod -l app=gateway -o jsonpath='{.items[0].status.containerStatuses[0].restartCount}')
[ "$r" = 0 ] && ok "gateway restarts = 0" || bad "gateway restarts = $r"
echo "--- gateway log tail"; $K logs deploy/gateway --tail=8 | sed 's/^/    /'
echo "--- result: $PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
