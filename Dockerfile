# syntax=docker/dockerfile:1
FROM rust:1.100-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends cmake clang protobuf-compiler && rm -rf /var/lib/apt/lists/*
# Opt-in TLS image: --build-arg FEATURES=gateway-core/tls-rustls
ARG FEATURES=""
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p gateway-cli ${FEATURES:+--features $FEATURES} \
 && cargo build --release --locked --manifest-path examples/upstream/Cargo.toml

FROM gcr.io/distroless/cc-debian12:nonroot AS gateway
COPY --from=build /src/target/release/gateway /usr/local/bin/gateway
USER nonroot
EXPOSE 8080 9090
ENTRYPOINT ["/usr/local/bin/gateway", "run", "--config", "/etc/gateway/gateway.yaml"]

FROM gcr.io/distroless/cc-debian12:nonroot AS upstream
COPY --from=build /src/examples/upstream/target/release/example-upstream /usr/local/bin/example-upstream
USER nonroot
ENTRYPOINT ["/usr/local/bin/example-upstream"]
