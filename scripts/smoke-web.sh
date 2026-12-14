#!/usr/bin/env bash
# Checks the five pages of the static site: each answers 200 and carries
# CoinGecko's two attribution links in its HTML, and an unknown page is 404.
#
#   bash scripts/smoke-web.sh                          # the export on disk, web/out
#   bash scripts/smoke-web.sh https://broker.ansht.in  # a served site, with curl
#
# On disk a page is found the way Cloudflare's assets find it: /new is
# new.html. Build the export first (web/README.md).
set -uo pipefail
cd "$(dirname "$0")/.."
base=${1:-web/out}
page=$(mktemp)
trap 'rm -f "$page"' EXIT
failed=0
for want in "200 /" "200 /new" "200 /plan" "200 /m" "200 /m/report" "404 /no-such-page"; do
  status=${want%% *} path=${want#* }
  if [[ $base == http* ]]; then
    code=$(curl -s -o "$page" -w '%{http_code}' "$base$path")
  else
    file=$base$path.html
    [ "$path" = / ] && file=$base/index.html
    if [ -f "$file" ]; then cp "$file" "$page"; code=200; else : > "$page"; code=404; fi
  fi
  links=0
  grep -q 'href="https://www.coingecko.com/en/api"' "$page" && links=$((links + 1))
  grep -q 'href="https://www.geckoterminal.com"' "$page" && links=$((links + 1))
  if [ "$code" = "$status" ] && { [ "$status" != 200 ] || [ "$links" = 2 ]; }; then
    echo "PASS  $code $path (attribution links: $links of 2)"
  else
    echo "FAIL  $code $path (wanted $status; attribution links: $links of 2)"
    failed=1
  fi
done
exit $failed
