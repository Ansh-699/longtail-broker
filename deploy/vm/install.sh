#!/usr/bin/env bash
# Installs broker-agent on the shared VM from the CI artifact
# broker-agent-linux-x86_64 (ci.yml, job broker-agent-release).
#
#   sudo bash install.sh <artifact directory>
#
# It checks the binary against broker-agent.sha256 and refuses to go on when
# they differ. Then it installs the binary as
# /opt/longtail/broker/broker-agent-<sha8>, points the symlink
# /opt/longtail/broker/broker-agent at it, installs the two systemd units
# (seller; house buyer and faucet) and reloads systemd.
#
# It does not start, restart or enable a service, read or write the env file
# or a key file, create the longtail user, or touch Caddy. What is left for
# the operator is printed at the end. Running it again with the same
# artifact changes nothing.
set -euo pipefail

units=(longtail-broker-seller.service longtail-broker-buyer.service)
usage="usage: install.sh <artifact directory holding broker-agent, broker-agent.sha256 and ${units[*]}>"
[ "$#" -eq 1 ] || { echo "$usage" >&2; exit 2; }
src="$(cd "$1" && pwd)"
for file in broker-agent broker-agent.sha256 "${units[@]}"; do
  [ -f "$src/$file" ] || { echo "install.sh: $src/$file is missing" >&2; echo "$usage" >&2; exit 2; }
done

# The checksum the artifact carries for the file named broker-agent, against
# the binary's own. Nothing is installed unless they are equal.
expected="$(awk '$2 == "broker-agent" || $2 == "*broker-agent" { print $1 }' "$src/broker-agent.sha256")"
actual="$(sha256sum "$src/broker-agent" | cut -d ' ' -f 1)"
if ! [[ "$expected" =~ ^[0-9a-f]{64}$ ]]; then
  echo "install.sh: broker-agent.sha256 holds no SHA-256 for broker-agent; nothing installed" >&2
  exit 1
fi
if [ "$expected" != "$actual" ]; then
  echo "install.sh: checksum mismatch, nothing installed" >&2
  echo "  broker-agent.sha256 says $expected" >&2
  echo "  broker-agent is         $actual" >&2
  exit 1
fi
echo "checksum ok: $actual"

[ "$(id -u)" -eq 0 ] || { echo "install.sh: run as root (it writes /opt/longtail/broker, /var/lib/longtail/broker and /etc/systemd/system)" >&2; exit 1; }
id longtail >/dev/null 2>&1 || { echo "install.sh: the user longtail does not exist; this script does not create it" >&2; exit 1; }

home=/opt/longtail/broker
keys=/etc/longtail/broker
state=/var/lib/longtail/broker
binary="broker-agent-${actual:0:8}"

# mkdir -p leaves a directory that is already there as it is: /opt/longtail,
# /etc/longtail and /var/lib/longtail may be shared with other services.
mkdir -p /opt/longtail /etc/longtail /var/lib/longtail
[ -d "$home" ] || install -d -o root -g longtail -m 0750 "$home"
# Root's alone: systemd reads the key files and hands each unit its own
# (LoadCredential). The operator puts the key files in it; this script does not.
install -d -o root -g root -m 0700 "$keys"   # also when it exists: an earlier setup may have left it to another owner
# Both units mount this directory writable, so it must exist before they
# start. It holds the two SQLite files and nothing else.
[ -d "$state" ] || install -d -o longtail -g longtail -m 0750 "$state"

if [ -f "$home/$binary" ] && [ "$(sha256sum "$home/$binary" | cut -d ' ' -f 1)" = "$actual" ]; then
  echo "binary already installed: $home/$binary"
else
  # The artifact does not keep the executable bit; -m 0750 sets it.
  install -o root -g longtail -m 0750 "$src/broker-agent" "$home/$binary"
  echo "binary installed: $home/$binary"
fi

# A new link moved over the old one: the path always names a whole binary.
ln -sfn "$binary" "$home/broker-agent.next"
mv -Tf "$home/broker-agent.next" "$home/broker-agent"
echo "symlink: $home/broker-agent -> $binary"

for unit in "${units[@]}"; do
  install -o root -g root -m 0644 "$src/$unit" "/etc/systemd/system/$unit"
done
systemctl daemon-reload
echo "units installed: ${units[*]} (systemd reloaded; no service was started or restarted)"

cat <<EOF

Left for the operator:

1. Env file (this script never reads or writes it). First install only:
     install -o root -g longtail -m 0640 $src/broker.env.example /etc/longtail/broker.env
   then fill in BROKER_PROGRAM_ID, HOUSE_AGENT and WORKER_SERVICE_TOKEN. It
   holds no key and no path of a key file.
2. Key files, mode 0600 and owned by root (systemd hands each unit its own
   two; no service user can open the files themselves):
     install -o root -g root -m 0600 <agent key file>    $keys/agent.json
     install -o root -g root -m 0600 <reporter key file> $keys/reporter.json
     install -o root -g root -m 0600 <house key file>    $keys/house.json
     install -o root -g root -m 0600 <faucet key file>   $keys/faucet.json
3. Nothing else may listen on the two ports: ss -ltn | grep -E ':880[34] ' prints nothing before the first start.
4. Start them:
     first install: systemctl enable --now ${units[*]}
     upgrade:       systemctl restart ${units[*]}
   then: systemctl status ${units[*]}
         curl -fsS http://127.0.0.1:8803/status && curl -fsS http://127.0.0.1:8804/status
5. Caddy (first install only): paste Caddyfile.broker inside the existing
   api.ansht.in site block and change nothing else, then
     caddy validate --config /etc/caddy/Caddyfile && systemctl reload caddy
     curl -fsS https://api.ansht.in/broker/healthz && curl -fsS https://api.ansht.in/broker/house/healthz

Roll back: ln -sfn broker-agent-<older sha8> $home/broker-agent && systemctl restart ${units[*]}
Installed binaries:
EOF
for installed in "$home"/broker-agent-*; do
  echo "  ${installed##*/}"
done
