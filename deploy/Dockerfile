# Image of the registry server. Build it from the root of the repository:
#   docker build -f deploy/Dockerfile .
FROM rust:1-alpine AS build
WORKDIR /build
COPY . .
# The caches make later builds on the same machine faster.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo build --release --locked -p mmmpm-server \
    && cp target/release/mmmpm-server /usr/local/bin/

FROM alpine:3
RUN adduser -D -H -u 10001 mmmpm && install -d -o mmmpm -g mmmpm /data/files
COPY --from=build /usr/local/bin/mmmpm-server /usr/local/bin/
USER mmmpm
ENV MMMPM_LISTEN=0.0.0.0:8080 MMMPM_STORAGE=/data/files
VOLUME /data/files
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --start-interval=1s \
    CMD ["wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8080/health"]
CMD ["mmmpm-server"]
