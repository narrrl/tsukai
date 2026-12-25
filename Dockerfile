# syntax=docker/dockerfile:1
FROM oven/bun:1-debian AS web
WORKDIR /web
COPY web/package.json web/bun.lock ./
RUN bun install --frozen-lockfile
COPY web .
RUN bun run build

FROM rust:1.96-bookworm AS build
ARG JOBS=default
WORKDIR /src
COPY . .
COPY --from=web /web/dist web/dist
# Cargo goes by file times. A source edited while an earlier image was being
# built would look older than what the cache holds of it, and be left out.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    find crates web/dist -type f -exec touch {} + \
 && cargo build --release --locked --jobs ${JOBS} -p tsukai \
 && cp target/release/tsukai /tsukai \
 && mkdir -p /volumes/data /volumes/downloads /volumes/engine /volumes/run

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /tsukai /usr/local/bin/tsukai
# Owned by the nonroot user, so new named volumes mounted here are writable.
COPY --from=build --chown=65532:65532 /volumes/data /data
COPY --from=build --chown=65532:65532 /volumes/downloads /downloads
COPY --from=build --chown=65532:65532 /volumes/engine /engine
COPY --from=build --chown=65532:65532 /volumes/run /run/tsukai
LABEL org.opencontainers.image.source=https://github.com/narrrl/tsukai \
      org.opencontainers.image.description="Follows series and files new episodes and chapters into Proton Drive" \
      org.opencontainers.image.licenses=MIT
EXPOSE 8486
ENTRYPOINT ["/usr/local/bin/tsukai"]
CMD ["serve"]
