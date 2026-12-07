#!/usr/bin/env bash
# check_web_sites_ship_security_headers.sh
#
# Each site under `web/apps/` ships the headers a browser needs to treat it as
# the static site it is: `static/_headers` (Cloudflare Pages reads it) sets
# `X-Content-Type-Options: nosniff`, a `Referrer-Policy` and a
# `frame-ancestors` policy, and the app's `vite.config.ts` passes the shared
# `csp` to SvelteKit, which writes the script hash into every prerendered page.
# A site added without them would be served with no policy and nothing would
# go red.
#
# `$1` is the repository root, as for every gate in this folder.
set -euo pipefail

ROOT="${1:-$(pwd)}"
status=0

fail() {
  echo "$1"
  status=1
}

shopt -s nullglob
apps=("$ROOT"/web/apps/*/)
if [ "${#apps[@]}" -eq 0 ]; then
  echo "check_web_sites_ship_security_headers: FAIL — no site under ${ROOT}/web/apps"
  exit 1
fi

for app in "${apps[@]}"; do
  name="${app%/}"
  name="${name##*/}"
  headers="${app}static/_headers"
  if [ ! -f "$headers" ]; then
    fail "web/apps/${name}: no static/_headers"
  else
    for needle in 'X-Content-Type-Options:[[:space:]]*nosniff' 'Referrer-Policy:' "frame-ancestors"; do
      grep -qE "$needle" "$headers" || fail "web/apps/${name}/static/_headers: missing ${needle}"
    done
  fi
  grep -qE '^[[:space:]]+csp,[[:space:]]*$' "${app}vite.config.ts" 2>/dev/null \
    || fail "web/apps/${name}/vite.config.ts: the shared csp is not passed to sveltekit()"
done

if [ "$status" -ne 0 ]; then
  echo "check_web_sites_ship_security_headers: FAIL"
  exit 1
fi
echo "check_web_sites_ship_security_headers: OK"
