FROM debian:bookworm-slim AS runtime
ARG MYSCOUTEE_API_UID=10001
ARG MYSCOUTEE_API_GID=10001
# BusyBox provides the local HTTP health probe. Leave apt and its TLS library
# (which embeds private key test data) out of every shipped layer.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates busybox imagemagick webp tzdata && \
    busybox --list | grep -qx wget && ln -s /bin/busybox /usr/bin/wget && \
    dpkg --purge apt libapt-pkg6.0 libgnutls30 && \
    rm -rf /var/lib/apt/lists/* && \
    install -d -m 0700 -o "$MYSCOUTEE_API_UID" -g "$MYSCOUTEE_API_GID" \
      /etc/myscoutee/configuration \
      /var/lib/myscoutee/registry-demo/keys \
      /var/lib/myscoutee/registry-demo/state && \
    install -d -o "$MYSCOUTEE_API_UID" -g "$MYSCOUTEE_API_GID" \
      /var/lib/myscoutee/update/staging \
      /var/lib/myscoutee/update/requests \
      /var/lib/myscoutee/update/jobs

FROM scratch
ARG MYSCOUTEE_API_UID=10001
ARG MYSCOUTEE_API_GID=10001
COPY --from=runtime / /
EXPOSE 8080
COPY --chmod=0555 server /usr/local/bin/myscoutee-server
USER ${MYSCOUTEE_API_UID}:${MYSCOUTEE_API_GID}
ENTRYPOINT ["/usr/local/bin/myscoutee-server"]
