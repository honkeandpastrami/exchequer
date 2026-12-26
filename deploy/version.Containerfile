# An image as released: the one CI built from the released commit (`IMAGE`),
# with its version set. The programs read it when they
# start, so nothing is rebuilt (.github/workflows/release.yml).
ARG IMAGE
FROM ${IMAGE}
ARG EXCHEQUER_VERSION
ENV EXCHEQUER_VERSION=${EXCHEQUER_VERSION}
# Which releases work with each version of the database (deploy/versions).
ARG EXCHEQUER_VERSIONS
ENV EXCHEQUER_VERSIONS=${EXCHEQUER_VERSIONS}
