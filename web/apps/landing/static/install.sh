#!/bin/sh
# Axle installer (Debian / Ubuntu).
#
#   curl -fsSL https://axle-lang.dev/install.sh | sh
#
# Mirrors packaging/docker-prod-iso/Dockerfile: trust the apt signing
# key, add the apt.axle-lang.dev repository, then install the `axle`
# package (an lld alternative and a C driver are pulled in automatically
# as dependencies; LLVM itself is linked into the binary).
# For non-Debian systems, build from source:
#   https://github.com/Axle-lang/Axle  (Rust stable + LLVM 21)
set -eu

die() { printf 'axle-install: %s\n' "$1" >&2; exit 1; }

command -v apt-get >/dev/null 2>&1 || die \
  "this installer targets Debian/Ubuntu (apt). Build from source instead: https://github.com/Axle-lang/Axle"

# Run privileged steps with sudo unless already root.
if [ "$(id -u)" -eq 0 ]; then
  SUDO=
else
  command -v sudo >/dev/null 2>&1 || die "root privileges required (install sudo, or run as root)"
  SUDO=sudo
fi

echo "==> Installing Axle from apt.axle-lang.dev"
$SUDO apt-get update
$SUDO apt-get install -y --no-install-recommends ca-certificates curl gnupg

$SUDO install -m 0755 -d /etc/apt/keyrings
curl -fsSL https://apt.axle-lang.dev/key.asc | $SUDO gpg --dearmor -o /etc/apt/keyrings/axle.gpg
echo "deb [signed-by=/etc/apt/keyrings/axle.gpg arch=amd64] https://apt.axle-lang.dev stable main" \
  | $SUDO tee /etc/apt/sources.list.d/axle.list >/dev/null

$SUDO apt-get update
$SUDO apt-get install -y axle

echo
axle --version
echo "==> Done. Try: axle --help"
