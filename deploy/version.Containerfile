# The server image as released: the image CI built from the released commit
# (`IMAGE`), with its version set. The server reads EXCHEQUER_VERSION when it
# starts, so nothing is rebuilt (.github/workflows/release.yml).
ARG IMAGE
FROM ${IMAGE}
ARG EXCHEQUER_VERSION
ENV EXCHEQUER_VERSION=${EXCHEQUER_VERSION}
