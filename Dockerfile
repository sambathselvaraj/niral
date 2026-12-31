FROM node:24-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY assets/fonts /src/assets/fonts
COPY docs /src/docs
COPY web ./
RUN npm run build && mv dist/licenses.md /licenses.md \
    && { printf '\n## @fontsource-variable/archivo\n\n'; cat node_modules/@fontsource-variable/archivo/LICENSE; } >> /licenses.md

FROM rust:1-bookworm AS server
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY assets assets
COPY crates crates
COPY scripts scripts
# Fewer jobs need less memory: docker build --build-arg JOBS=2 .
ARG JOBS=4
# The caches spare the next build from compiling every dependency again.
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target \
    cargo build --release --locked --jobs "$JOBS" -p reporter-server \
    && cp target/release/reporter-server /usr/local/bin/ \
    && scripts/licenses.sh > /licenses.md

FROM debian:12-slim
LABEL org.opencontainers.image.title="Niral" \
    org.opencontainers.image.description="Self-hosted report designer" \
    org.opencontainers.image.source="https://github.com/sambathselvaraj/niral" \
    org.opencontainers.image.licenses="MIT"
RUN useradd --system --uid 10001 --home-dir /data reporter \
    && install -d -o reporter -g nogroup -m 700 /data
COPY --from=server /usr/local/bin/reporter-server /usr/local/bin/
COPY --from=web /src/web/dist /srv/web
COPY LICENSE /usr/share/doc/niral/LICENSE
COPY assets/fonts/LICENSE-OFL.txt /usr/share/doc/niral/fonts.txt
COPY --from=server /licenses.md /usr/share/doc/niral/server.md
COPY --from=web /licenses.md /usr/share/doc/niral/web.md
ENV REPORTER_LISTEN=0.0.0.0:8080 REPORTER_DATA_DIR=/data REPORTER_WEB_DIR=/srv/web
USER reporter
VOLUME /data
EXPOSE 8080
ENTRYPOINT ["reporter-server"]
