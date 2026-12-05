#!/bin/sh
# Print a RAM-backed scratch directory the compile-and-run corpus can
# safely use, or print nothing when this host has none.
#
# `make corpus` points TMPDIR at whatever this prints, which moves every
# artefact the corpus produces — the codegen object scratch dir and the
# sample executables alike, both reached through `std::env::temp_dir()` —
# off the disk. Printing nothing is the normal outcome on most hosts and
# simply leaves TMPDIR alone.
#
# Silence is the answer for each way the shortcut can go wrong:
#
#   - no such directory: macOS and Windows have no /dev/shm, and both are
#     in the CI matrix;
#   - mounted `noexec`: the tmpfs would accept the linked executable and
#     then refuse to run it, turning every exit-code assertion in the
#     corpus into a spawn failure;
#   - too small: a container's /dev/shm defaults to 64 MB, which a large
#     runner overruns mid-suite and reports as a link failure.
#
# The size floor is derived, not guessed: the corpus caps itself at one
# in-flight work unit per core, and each holds one sample binary (~350 KB,
# ~600 KB for the collection-heavy ones) plus one object file.
#
# Usage: sh tools/scripts/ram_scratch.sh [dir]   (default: /dev/shm)

set -u

dir=${1:-/dev/shm}
[ -d "$dir" ] || exit 0
[ -w "$dir" ] || exit 0

cores=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)
case $cores in
    ''|*[!0-9]*) cores=4 ;;
esac

# 8 MB per core is the measured per-work-unit peak with a wide margin;
# the 256 MB floor keeps a low-core host from accepting a tmpfs so small
# that a single unusually large sample fills it.
need=$((cores * 8 * 1024))
[ "$need" -lt 262144 ] && need=262144

avail=$(df -Pk "$dir" 2>/dev/null | awk 'NR == 2 { print $4 }')
case ${avail:-} in
    ''|*[!0-9]*) exit 0 ;;
esac
[ "$avail" -ge "$need" ] || exit 0

probe="$dir/.axle_exec_probe.$$"
printf '#!/bin/sh\ntrue\n' >"$probe" 2>/dev/null || exit 0
chmod +x "$probe" 2>/dev/null || { rm -f "$probe"; exit 0; }
"$probe" 2>/dev/null || { rm -f "$probe"; exit 0; }
rm -f "$probe"

printf '%s\n' "$dir"
