# FMCP image (plan 04, task 6): UI build -> static musl binary -> alpine runtime.
#
# The final stage is alpine rather than `FROM scratch`: the runtime needs
# /bin/sh for docker/entrypoint.sh and musl libc/sqlite shared libraries
# the static binary links against. TLS is rustls+webpki-roots, so no CA
# bundle is required at runtime.

FROM node:22-alpine AS ui
WORKDIR /ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci
COPY ui/ ./
RUN npm run build

FROM rust:1-alpine AS builder
RUN apk add --no-cache musl-dev sqlite-dev pkgconf
WORKDIR /src
COPY . .
COPY --from=ui /ui/dist ./ui/dist
RUN rustup target add x86_64-unknown-linux-musl \
    && cargo build --release -p fmcp --features embed-ui \
        --target x86_64-unknown-linux-musl

FROM alpine:3
RUN apk add --no-cache ca-certificates
COPY --from=builder /src/target/x86_64-unknown-linux-musl/release/fmcp /fmcp
COPY docker/entrypoint.sh /entrypoint.sh
RUN chmod +x /entrypoint.sh && mkdir -p /data
VOLUME /data
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=5s --start-period=10s --retries=3 \
    CMD /fmcp health --url http://127.0.0.1:8080 || exit 1
ENTRYPOINT ["/entrypoint.sh"]
CMD ["serve", "--config", "/data/fmcp.toml"]
