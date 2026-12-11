# FMCP image (plan 04, task 6): UI build -> static musl binary -> alpine runtime.
#
# The final stage is alpine rather than `FROM scratch`: the runtime needs
# /bin/sh for docker/entrypoint.sh and musl libc/sqlite shared libraries
# the static binary links against. TLS is rustls+webpki-roots, so no CA
# bundle is required at runtime.

FROM node:22-alpine@sha256:2dcba0c1231f6aeb65339ab6c76a46f4c1e5f697de5a48243abdcbf50edbc498 AS ui
WORKDIR /ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci
COPY ui/ ./
RUN npm run build

FROM rust:1-alpine@sha256:18f976945a72e7862f00f6aa3b3c96e4abb0db4316dbb098498b0eb1b936c915 AS builder
RUN apk add --no-cache musl-dev sqlite-dev pkgconf
WORKDIR /src
COPY . .
COPY --from=ui /ui/dist ./ui/dist
RUN rustup target add x86_64-unknown-linux-musl \
    && cargo build --release -p fmcp --features embed-ui \
        --target x86_64-unknown-linux-musl

FROM alpine:3@sha256:69447917796609cfd4bc55d0e4989e311549510ca3c5ee4eb768e25dce5f78bc
RUN apk add --no-cache ca-certificates \
    && addgroup -S fmcp && adduser -S fmcp -G fmcp -h /data fmcp
COPY --from=builder /src/target/x86_64-unknown-linux-musl/release/fmcp /fmcp
COPY docker/entrypoint.sh /entrypoint.sh
RUN chmod +x /entrypoint.sh && mkdir -p /data && chown fmcp:fmcp /data
VOLUME /data
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=3 \
    CMD /fmcp health --url http://127.0.0.1:8080 || exit 1
USER fmcp
ENTRYPOINT ["/entrypoint.sh"]
CMD ["/fmcp", "serve", "--config", "/data/fmcp.toml"]
