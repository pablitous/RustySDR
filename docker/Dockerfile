# syntax=docker/dockerfile:1
# Imagen de rsdr: un solo binario con la web embebida.
#   docker build -f docker/Dockerfile -t rustysdr .

FROM node:22-trixie-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock config.example.toml ./
COPY crates crates
COPY apps apps
COPY vendor vendor
COPY --from=web /src/web/dist web/dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p rustysdr && cp target/release/rustysdr /usr/local/bin/rustysdr

# Decodificadores de WSJT-X (FT8, FT4, WSPR): solo los programas jt9 y wsprd, sin la interfaz
# gráfica de WSJT-X ni sus dependencias de escritorio.
FROM debian:trixie-slim AS wsjtx
WORKDIR /tmp/wsjtx
RUN apt-get update \
 && apt-get download wsjtx \
 && dpkg-deb -x wsjtx_*.deb root \
 && install -D -m 0755 root/usr/bin/jt9 /out/jt9 \
 && install -D -m 0755 root/usr/bin/wsprd /out/wsprd

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      libfftw3-single3 libgfortran5 libgomp1 libqt5core5t64 \
      rtl-433 \
      libsoapysdr0.8 soapysdr-tools \
      soapysdr0.8-module-airspy soapysdr0.8-module-bladerf soapysdr0.8-module-hackrf \
      soapysdr0.8-module-lms7 soapysdr0.8-module-redpitaya soapysdr0.8-module-remote \
 && rm -rf /var/lib/apt/lists/*
COPY --from=wsjtx /out/jt9 /out/wsprd /usr/local/bin/
RUN useradd --system --uid 1000 --home /data rustysdr \
 && mkdir -p /data && chown rustysdr /data
COPY --from=build /usr/local/bin/rustysdr /usr/local/bin/rustysdr
COPY config.example.toml /usr/share/rustysdr/config.example.toml

USER rustysdr
WORKDIR /data
ENV RSDR_CONFIG=/data/config.toml \
    RSDR_LOG_JSON=true
EXPOSE 8073
VOLUME ["/data"]
HEALTHCHECK --interval=30s --timeout=5s CMD ["rustysdr", "healthcheck"]
ENTRYPOINT ["rustysdr"]
