# Build from the repository root, because the relay shares the relay-proto crate in core/:
#   docker build -f relay/Dockerfile -t whimbrel-relay .
FROM rust:1-slim-bookworm AS build
WORKDIR /src
# core/ holds relay-proto and the workspace manifest it inherits its package fields from.
COPY core ./core
COPY relay ./relay
RUN cargo build --release --locked --manifest-path relay/Cargo.toml

FROM debian:bookworm-slim
RUN useradd --system --no-create-home --uid 10001 relay
COPY --from=build /src/relay/target/release/whimbrel-relay /usr/local/bin/whimbrel-relay
USER relay
# Public TLS (SNI routing) and control TLS. Set RELAY_PUBLIC_ADDR and RELAY_CONTROL_ADDR to match.
EXPOSE 8080 8443
ENTRYPOINT ["/usr/local/bin/whimbrel-relay"]
