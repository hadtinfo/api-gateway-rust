#!/bin/sh
# TLS spike (ADR 0001): gateway built with --features tls-rustls must negotiate X25519MLKEM768.
# NOTE: superseded by the automated test crates/gateway-core/tests/tls.rs (CI job `tls`);
# kept as a manual reproduction aid / documentation.
# Usage: run from examples/tls-spike. Needs openssl, cargo.
set -e
d=$(mktemp -d); cd "$(dirname "$0")"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout $d/ca.key -out $d/ca.crt -days 2 -subj /CN=testca 2>/dev/null
openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout $d/srv.key -out $d/srv.csr -subj /CN=localhost 2>/dev/null
printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n' > $d/ext.cnf
openssl x509 -req -in $d/srv.csr -CA $d/ca.crt -CAkey $d/ca.key -CAcreateserial -out $d/srv.crt -days 2 -extfile $d/ext.cnf 2>/dev/null
cat > $d/gw.yaml <<EOF
listen: {http: "127.0.0.1:8443", tls: {cert: $d/srv.crt, key: $d/srv.key}}
admin: {listen: "127.0.0.1:9099"}
upstreams: [{name: u, endpoints: ["127.0.0.1:9"]}]
routes: [{name: r, match: {path_prefix: /}, upstream: u}]
EOF
(cd ../.. && cargo build -p gateway-cli --features gateway-core/tls-rustls)
../../target/debug/gateway run --config $d/gw.yaml & gw=$!
sleep 3; cp $d/ca.crt ca.crt
cargo run -q; rm -f ca.crt; kill $gw
