#!/usr/bin/env bash
# Fetches every route of the built app with curl and checks the status and
# CoinGecko's two attribution links in the served HTML. Run the app against
# the fixture server first (README, "Verification"):
#
#   bash scripts/smoke-web.sh [http://127.0.0.1:3100]
set -uo pipefail
base=${1:-http://127.0.0.1:3100}
mandate=9tx4seFJySyuKkR9TyJJYdrvejBnJWVDSwBSKFCxXFxk   # the fixture's mandate
mint=8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR      # the fixture's token
page=$(mktemp)
trap 'rm -f "$page"' EXIT
failed=0
for want in "200 /" "200 /new" "200 /new?mint=$mint" "200 /m/$mandate" "200 /m/$mandate/report" "200 /m/not-an-address" "404 /no-such-page"; do
  status=${want%% *} path=${want#* }
  code=$(curl -s -o "$page" -w '%{http_code}' "$base$path")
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
