# FMCP image (plan 04, task 6): UI build -> static musl binary -> alpine runtime.
#
# The final stage is alpine rather than `FROM scratch`: the runtime needs
# /bin/sh for docker/entrypoint.sh and musl libc/sqlite shared libraries
# the static binary links against. TLS is rustls+webpki-roots, so no CA
# bundle is required at runtime. libstdc++/libgcc/libatomic are the
# system libraries the downloaded Node musl binary links against
# (verified by Docker smoke); they are not a bundled runtime.

FROM node:22-alpine@sha256:2dcba0c1231f6aeb65339ab6c76a46f4c1e5f697de5a48243abdcbf50edbc498 AS ui
WORKDIR /ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci
COPY ui/ ./
RUN npm run build

FROM rust:1-alpine@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915 AS builder
# BuildKit predefined TARGETARCH (amd64|arm64) selects the musl target, so
# one Dockerfile publishes the multi-arch manifest. Local non-BuildKit
# builds fall back to FMCP_TARGET=x86_64-unknown-linux-musl via --build-arg.
ARG TARGETARCH
ARG FMCP_TARGET=
RUN apk add --no-cache musl-dev sqlite-dev pkgconf
WORKDIR /src
COPY . .
COPY --from=ui /ui/dist ./ui/dist
RUN set -eu; \
    if [ -n "$FMCP_TARGET" ]; then \
        target="$FMCP_TARGET"; \
    elif [ "$TARGETARCH" = "amd64" ]; then \
        target=x86_64-unknown-linux-musl; \
    elif [ "$TARGETARCH" = "arm64" ]; then \
        target=aarch64-unknown-linux-musl; \
    else \
        echo "unsupported TARGETARCH '$TARGETARCH' (expected amd64 or arm64; or pass --build-arg FMCP_TARGET=...) " >&2; \
        exit 1; \
    fi; \
    rustup target add "$target" \
    && cargo build --release -p fmcp --features embed-ui \
        --target "$target" \
    && mkdir -p /out && cp "target/$target/release/fmcp" /out/fmcp

FROM alpine:3@sha256:69447917796609cfd4bc55d0e4989e311549510ca3c5ee4eb768e25dce5f78bc
RUN apk add --no-cache ca-certificates libstdc++ libgcc libatomic \
    && addgroup -S fmcp && adduser -S fmcp -G fmcp -h /data fmcp
COPY --from=builder /out/fmcp /fmcp
COPY docker/entrypoint.sh /entrypoint.sh
RUN chmod +x /entrypoint.sh && mkdir -p /data && chown fmcp:fmcp /data
VOLUME /data
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=3 \
    CMD /fmcp health --url http://127.0.0.1:8080 || exit 1
USER fmcp
ENTRYPOINT ["/entrypoint.sh"]
CMD ["/fmcp", "serve", "--config", "/data/fmcp.toml"]
