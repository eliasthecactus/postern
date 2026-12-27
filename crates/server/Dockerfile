# The program is built outside, natively for each processor. See .github/workflows/release.yml.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
ARG TARGETARCH
COPY ${TARGETARCH}/postern-server /usr/local/bin/postern-server
# A new volume takes its owner from here.
COPY --chown=nonroot:nonroot data /data
ENV POSTERN_DATA=/data
VOLUME /data
EXPOSE 7443
HEALTHCHECK --interval=30s --timeout=10s --start-period=10s CMD ["postern-server", "health"]
ENTRYPOINT ["postern-server"]
