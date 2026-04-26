#!/usr/bin/env bash
# Build the Axle CI image and push it to the GitLab Container Registry.
#
# Usage (from repo root):
#     ./.gitlab/docker/build-and-push.sh
#
# Pre-reqs:
#     - Docker daemon running.
#     - `docker login registry.gitlab.com` already done with a Personal
#       Access Token that has `write_registry` scope.
#
# Pinned to `:latest` only. CI references the `:latest` tag. If you
# need a versioned snapshot, tag it manually after this script exits.

set -euo pipefail

REGISTRY="${CI_REGISTRY:-registry.gitlab.com}"
PROJECT_PATH="${CI_PROJECT_PATH:-axle-lang/axle}"
IMAGE="${REGISTRY}/${PROJECT_PATH}/ci"
TAG="latest"

cd "$(dirname "$0")"

echo "Building ${IMAGE}:${TAG} …"
docker build -t "${IMAGE}:${TAG}" .

echo "Pushing …"
docker push "${IMAGE}:${TAG}"

echo "Done. CI image is ${IMAGE}:${TAG}."
