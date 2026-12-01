FROM rust:1.98.1-bookworm@sha256:93ce27a88655056a51dbdd8f5f2d7ddc071c7b0070fb288a37b5a285fc83971e AS rust-base

FROM rust-base AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
# Compiled into metro-server for the agents' Metro docs tools.
COPY docs/ ./docs/
# `release` only from the official release image build; anything else is a
# source build that never checks for or offers updates (metro-release).
ARG METRO_RELEASE_CHANNEL=
RUN METRO_RELEASE_CHANNEL="$METRO_RELEASE_CHANNEL" cargo build --locked --release --bin metro-server --bin metro-runner

# The web app: the desktop app's NSH web build (static files), which
# metro-server serves at / (METRO_WEB_DIR). Built on the build machine's own
# platform with the pinned Longbridge Native Shell CLI and its web runtime;
# both archives are checked against these SHA-256 sums before use.
# The same pinned image as rust-base (it has curl), named directly: a
# platform flag on a stage reference isn't reliable across builders.
FROM --platform=$BUILDPLATFORM rust:1.98.1-bookworm@sha256:93ce27a88655056a51dbdd8f5f2d7ddc071c7b0070fb288a37b5a285fc83971e AS web-tools
ARG BUILDARCH
ARG NSH_VERSION=v0.6.1
ARG NSH_LINUX_X86_64_SHA256=9a7ac692f1c229df476be8ff83a3c5912d271453b644e313f02cb19d18696070
ARG NSH_LINUX_ARM64_SHA256=d7d54b8a62aa8bd4a9fb73fcc0abce8cc565185926f226aa90f48622f3e410a3
ARG NSH_WEB_SHA256=e509e35fbad261a4a5e27a9225c364ff0d9ddd202a638b02bbfd13fb5cd1b9f1
RUN set -eu; \
    case "$BUILDARCH" in \
      amd64) arch=x86_64; sum="$NSH_LINUX_X86_64_SHA256" ;; \
      arm64) arch=arm64; sum="$NSH_LINUX_ARM64_SHA256" ;; \
      *) echo "no pinned NSH CLI for build architecture $BUILDARCH" >&2; exit 1 ;; \
    esac; \
    base="https://github.com/longbridge/nsh/releases/download/$NSH_VERSION"; \
    curl --fail --silent --show-error --location --retry 3 -o /tmp/nsh.tar.gz "$base/nsh-linux-$arch.tar.gz"; \
    curl --fail --silent --show-error --location --retry 3 -o /tmp/nsh-web.tar.gz "$base/nsh-web.tar.gz"; \
    printf '%s  %s\n' "$sum" /tmp/nsh.tar.gz "$NSH_WEB_SHA256" /tmp/nsh-web.tar.gz | sha256sum --check -; \
    mkdir /opt/nsh-dist; \
    tar -xzf /tmp/nsh.tar.gz -C /opt/nsh-dist; \
    tar -xzf /tmp/nsh-web.tar.gz -C /opt/nsh-dist; \
    rm /tmp/nsh.tar.gz /tmp/nsh-web.tar.gz

# The NSH CLI needs glibc 2.39 (trixie); its output runs in any browser.
FROM --platform=$BUILDPLATFORM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS web
COPY --from=web-tools /opt/nsh-dist/nsh /opt/nsh
COPY apps/desktop/ /src/apps/desktop/
WORKDIR /src/apps/desktop
RUN /opt/nsh/bin/nsh package App.tsx --target web --icon assets/metro-256.png --out /web \
    && test -f /web/Metro/index.html

# The web build's third-party notices (licenses/, served with the site), the
# same list and checks as the desktop packages (packaging/package.py).
FROM web-tools AS web-notices
COPY --from=web /web/Metro /web/Metro
COPY packaging/package.py /src/packaging/package.py
COPY apps/desktop/src/ui/icons/ /src/apps/desktop/src/ui/icons/
COPY apps/desktop/src/ui/fonts/OFL.txt /src/apps/desktop/src/ui/fonts/OFL.txt
RUN python3 -B /src/packaging/package.py web-notices --nsh-root /opt/nsh-dist/nsh /web/Metro

FROM debian:bookworm-slim@sha256:734a72b3d6142a71993b4bc580ca01d8ca687f77a2c422d96a961d3376b179bc AS runtime
COPY --from=rust-base /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
# Pin the signed Debian archives as well as the base image. Refresh together.
RUN rm -f /etc/apt/sources.list.d/debian.sources \
    && printf '%s\n' \
      'deb [check-valid-until=no] https://snapshot.debian.org/archive/debian/20261120T000000Z/ bookworm main' \
      'deb [check-valid-until=no] https://snapshot.debian.org/archive/debian-security/20261120T000000Z/ bookworm-security main' \
      > /etc/apt/sources.list \
    && apt-get -o APT::Update::Error-Mode=any update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

FROM runtime AS server
RUN groupadd --gid 10001 metro \
    && useradd --uid 10001 --gid 10001 --no-create-home --no-log-init --shell /usr/sbin/nologin metro \
    && install -d -o metro -g metro /data
COPY --from=build /build/target/release/metro-server /usr/local/bin/metro-server
COPY --from=web-notices /web/Metro /usr/share/metro/web
COPY --from=web-notices /web/Metro/licenses /usr/share/metro/licenses
USER 10001:10001
WORKDIR /data
ENV METRO_BIND=0.0.0.0:8787 \
    METRO_DB=/data/metro.sqlite3 \
    METRO_WEB_DIR=/usr/share/metro/web
EXPOSE 8787
ENTRYPOINT ["/usr/local/bin/metro-server"]

FROM runtime AS runner
ARG RUNNER_UID=1000
ARG RUNNER_GID=1000
RUN groupadd --gid "$RUNNER_GID" metro \
    && useradd --uid "$RUNNER_UID" --gid "$RUNNER_GID" --create-home --no-log-init --shell /usr/sbin/nologin metro \
    && install -d -o metro -g metro /workspace
COPY --from=build /build/target/release/metro-runner /usr/local/bin/metro-runner
USER ${RUNNER_UID}:${RUNNER_GID}
WORKDIR /workspace
ENV HOME=/home/metro \
    METRO_WORKSPACE=/workspace \
    METRO_SANDBOX=none \
    METRO_RUNNER_PACKAGING=container
ENTRYPOINT ["/usr/local/bin/metro-runner"]
