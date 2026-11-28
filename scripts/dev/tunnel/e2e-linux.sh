#!/usr/bin/env bash
# BE-12 / FIX-BE12: Linux netns tunnel harness.
#
# --mode routes-only (CI until BE-10): isolated netns + ip tuntap +
#   proxy-os tunnel_routes apply/restore. Does not mutate the host default route.
# --mode full (BE-10): ns-client (fracture-service + xray tun) + ns-server
#   (VLESS + HTTP echo + DNS). Asserts tunnel egress, DNS-through-tunnel,
#   and route/resolv restore after disconnect / kill -9 xray / SIGTERM.
#
# Host safety: per-netns DNS via /etc/netns/<ns>/resolv.conf (ip-netns
# convention). Never bind-mount /etc/resolv.conf. The DNS backend is chosen
# explicitly (tunnel_routes --dns-backend resolv-conf; the service reads
# FRACTURE_TUNNEL_DNS_BACKEND) so host systemd-resolved is never driven.
# FAIL_AT=<step> injects a failure; cleanup restores then diffs host
# resolv/resolvectl/route/rule.
#
# Requires root, Linux, iproute2. No internet.
set -Eeuo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
MODE="routes-only"
NS_CLIENT="fr-be12-client"
NS_SERVER="fr-be12-server"
TUN_NAME="frctun0"
VETH_C="frvethc"
VETH_S="frveths"
CLIENT_IP="10.10.0.1"
SERVER_IP="10.10.0.2"
ECHO_IP="198.51.100.80"
PHYS_LOCAL="192.0.2.1"
PHYS_PEER="192.0.2.254"
PHYS_A="frphys0"
PHYS_B="frphys1"
FAKE_SERVER="203.0.113.5"
DNS_NAME="testhost.fracture"
TUN_ADDR="10.8.0.1"
WORK=""
TUNNEL_ROUTES_BIN=""
XRAY_BIN=""
SERVICE_BIN=""
IPC_CLIENT="${ROOT}/scripts/dev/tools/ipc-client.py"
TUN_FIXTURE="${ROOT}/build/xray/fixtures/vless-client-tun.json"
IPC_SOCK=""
FAILED=0
DNS_BACKEND="resolv-conf"
FAIL_AT="${FAIL_AT:-}"
HOST_BEFORE=""

usage() {
  cat <<'EOF'
usage: tunnel-e2e-linux.sh [--mode routes-only|full]

  routes-only  BE-09 apply/restore against a netns tuntap (CI default until BE-10)
  full         service + xray tun e2e (requires BE-10 Connect{mode:tunnel})

  FAIL_AT=<step>  inject a failure after that step (host must stay identical):
                  ns_create | before_apply | mid_apply | after_apply | after_apply2 | after_restore
                  (mid_apply makes the DNS step of apply fail via an immutable ns resolv.conf,
                  so apply must roll its routes back itself)
EOF
}

log() { printf 'be12: %s\n' "$*"; }
die() { printf 'be12: ERROR: %s\n' "$*" >&2; exit 1; }

fail_at() {
  local step="$1"
  if [[ "${FAIL_AT}" == "${step}" ]]; then
    die "injected failure at ${step}"
  fi
}

require_root_linux() {
  [[ "$(uname -s)" == "Linux" ]] || die "Linux only"
  [[ "$(id -u)" -eq 0 ]] || die "must run as root (sudo)"
  command -v ip >/dev/null || die "iproute2 required"
  command -v python3 >/dev/null || die "python3 required"
}

ns() {
  local name="$1"
  shift
  ip netns exec "${name}" "$@"
}

normalize_routes() {
  # Drop kernel lifetime / metric noise so restore compares equal.
  # grep -v on empty input is 1; keep pipefail by not using grep as the last filter.
  sed -E \
    -e 's/ proto kernel//' \
    -e 's/ proto static//' \
    -e 's/ proto boot//' \
    -e 's/ proto dhcp//' \
    -e 's/ metric [0-9]+//' \
    -e 's/ expires [0-9a-zA-Z]+//' \
    -e 's/[[:space:]]+/ /g' \
    -e 's/[[:space:]]+$//' \
    -e '/^$/d' \
    | sort
}

snapshot_ns() {
  local name="$1"
  local dest="$2"
  {
    echo '### ip route'
    ns "${name}" ip -4 route show | normalize_routes
    echo '### ip -6 route'
    ns "${name}" ip -6 route show | normalize_routes
    echo '### ip rule'
    ns "${name}" ip rule show
    echo '### ip -6 rule'
    ns "${name}" ip -6 rule show 2>/dev/null || true
    echo '### resolv'
    ns "${name}" cat /etc/resolv.conf
  } >"${dest}"
}

snapshot_host() {
  local dest="$1"
  {
    echo '### /etc/resolv.conf'
    if [[ -L /etc/resolv.conf ]]; then
      printf 'symlink=%s\n' "$(readlink /etc/resolv.conf)"
    fi
    cat /etc/resolv.conf 2>/dev/null || true
    if command -v resolvectl >/dev/null 2>&1; then
      echo '### resolvectl status'
      resolvectl status 2>&1 || true
    fi
    echo '### ip route'
    ip -4 route show | normalize_routes
    echo '### ip -6 route'
    ip -6 route show | normalize_routes
    echo '### ip rule'
    ip rule show
    echo '### ip -6 rule'
    ip -6 rule show 2>/dev/null || true
  } >"${dest}"
}

diff_snapshots() {
  local before="$1"
  local after="$2"
  local label="$3"
  if ! diff -u "${before}" "${after}"; then
    printf 'be12: FAIL snapshot mismatch after %s\n' "${label}" >&2
    return 1
  fi
  log "snapshot match after ${label}"
}

poll_until() {
  local label="$1"
  local attempts="$2"
  shift 2
  local i
  for i in $(seq 1 "${attempts}"); do
    if "$@"; then
      log "${label}: ready (${i}/${attempts})"
      return 0
    fi
    sleep 0.25
  done
  return 1
}

ns_routes_match_before() {
  snapshot_ns "${NS_CLIENT}" "${WORK}/poll-now.txt"
  diff -q "${WORK}/before.txt" "${WORK}/poll-now.txt" >/dev/null
}

service_dead() {
  local pid=""
  pid="$(cat "${WORK}/service.pid" 2>/dev/null || true)"
  [[ -z "${pid}" ]] && return 0
  ! kill -0 "${pid}" 2>/dev/null
}

prepare_netns_resolv() {
  local name="$1"
  mkdir -p "/etc/netns/${name}"
  cp "${WORK}/etc/resolv.conf" "/etc/netns/${name}/resolv.conf"
}

restore_ns_routes() {
  if [[ -z "${WORK}" || -z "${TUNNEL_ROUTES_BIN}" ]]; then
    return 0
  fi
  if [[ ! -f "${WORK}/tunnel-snapshot.json" ]]; then
    return 0
  fi
  if ! ip netns list 2>/dev/null | awk '{print $1}' | grep -qx "${NS_CLIENT}"; then
    return 0
  fi
  ns "${NS_CLIENT}" env FRACTURE_STATE_DIR="${WORK}/state" \
    "${TUNNEL_ROUTES_BIN}" restore --dns-backend "${DNS_BACKEND}" --snapshot "${WORK}/tunnel-snapshot.json" \
    >/dev/null 2>&1 || true
}

# Kill a recorded PID only when it is still in the expected netns and its comm
# matches (guards against PID reuse after the harness process died).
kill_verified() {
  local file="$1" netns="$2" comm_re="$3"
  local pid="" comm=""
  [[ -f "${file}" ]] || return 0
  pid="$(cat "${file}" 2>/dev/null || true)"
  [[ -n "${pid}" ]] || return 0
  if ! ip netns pids "${netns}" 2>/dev/null | grep -qx "${pid}"; then
    log "skip pid ${pid}: not in ${netns}"
    return 0
  fi
  comm="$(cat "/proc/${pid}/comm" 2>/dev/null || true)"
  if ! [[ "${comm}" =~ ${comm_re} ]]; then
    log "skip pid ${pid}: comm=${comm} !~ ${comm_re}"
    return 0
  fi
  kill "${pid}" 2>/dev/null || true
}

record_client_xray_pids() {
  local pid="" exe="" comm=""
  : >"${WORK}/xray-client.pid"
  while read -r pid; do
    [[ -n "${pid}" ]] || continue
    comm="$(cat "/proc/${pid}/comm" 2>/dev/null || true)"
    exe="$(readlink "/proc/${pid}/exe" 2>/dev/null || true)"
    if [[ "${comm}" == "xray" || "$(basename "${exe}")" == "xray" ]]; then
      printf '%s\n' "${pid}" >>"${WORK}/xray-client.pid"
    fi
  done < <(ip netns pids "${NS_CLIENT}" 2>/dev/null || true)
  if [[ ! -s "${WORK}/xray-client.pid" ]]; then
    die "no xray PID in netns ${NS_CLIENT}"
  fi
  log "recorded client xray pid(s): $(tr '\n' ' ' <"${WORK}/xray-client.pid")"
}

kill_recorded_client_xray() {
  local pid="" comm=""
  [[ -f "${WORK}/xray-client.pid" ]] || die "xray-client.pid missing"
  while read -r pid; do
    [[ -n "${pid}" ]] || continue
    if ! ip netns pids "${NS_CLIENT}" 2>/dev/null | grep -qx "${pid}"; then
      log "skip pid ${pid}: not in ${NS_CLIENT}"
      continue
    fi
    comm="$(cat "/proc/${pid}/comm" 2>/dev/null || true)"
    if [[ "${comm}" != "xray" ]]; then
      log "skip pid ${pid}: comm=${comm} (PID reuse)"
      continue
    fi
    kill -9 "${pid}" 2>/dev/null || true
  done <"${WORK}/xray-client.pid"
}

cleanup() {
  local rc=$?
  local host_rc=0
  # Restore ns routes before tearing the namespace down.
  restore_ns_routes
  if [[ -n "${IPC_SOCK}" && -S "${IPC_SOCK}" ]]; then
    python3 "${IPC_CLIENT}" --endpoint "${IPC_SOCK}" disconnect >/dev/null 2>&1 || true
  fi
  if [[ -n "${WORK}" && -d "${WORK}" ]]; then
    kill_verified "${WORK}/service.pid" "${NS_CLIENT}" '^fracture-servic'
    kill_verified "${WORK}/xray-server.pid" "${NS_SERVER}" '^xray$'
    kill_verified "${WORK}/echo.pid" "${NS_SERVER}" '^python3?$'
    kill_verified "${WORK}/dns.pid" "${NS_SERVER}" '^python3?$'
    if [[ -f "${WORK}/xray-client.pid" ]]; then
      kill_recorded_client_xray || true
    fi
  fi
  ip netns del "${NS_CLIENT}" 2>/dev/null || true
  ip netns del "${NS_SERVER}" 2>/dev/null || true
  rm -rf "/etc/netns/${NS_CLIENT}" "/etc/netns/${NS_SERVER}"
  if [[ -n "${HOST_BEFORE}" && -f "${HOST_BEFORE}" ]]; then
    snapshot_host "${WORK}/host-after.txt"
    if ! diff -u "${HOST_BEFORE}" "${WORK}/host-after.txt"; then
      printf 'be12: FAIL host resolv/route/rule mutated\n' >&2
      host_rc=1
      FAILED=1
    else
      log "host snapshot match (resolv/route/rule)"
    fi
  fi
  if [[ -n "${WORK}" && -d "${WORK}" ]]; then
    if [[ "${rc}" -ne 0 || "${FAILED}" -ne 0 || "${host_rc}" -ne 0 ]]; then
      log "keeping ${WORK} for diagnosis"
    else
      rm -rf "${WORK}"
    fi
  fi
  if [[ "${host_rc}" -ne 0 ]]; then
    exit 1
  fi
}

is_native_exe() {
  local path="$1"
  [[ -x "${path}" ]] || return 1
  case "$(uname -s)" in
    Linux)
      [[ "$(head -c 4 "${path}")" == $'\x7fELF' ]]
      ;;
    *)
      return 0
      ;;
  esac
}

find_tunnel_routes_bin() {
  local candidate target_root
  target_root="${CARGO_TARGET_DIR:-${ROOT}/target}"
  for candidate in \
    "${target_root}/debug/examples/tunnel_routes" \
    "${target_root}/release/examples/tunnel_routes" \
    "${ROOT}/target/debug/examples/tunnel_routes" \
    "${ROOT}/target/release/examples/tunnel_routes"; do
    if is_native_exe "${candidate}"; then
      TUNNEL_ROUTES_BIN="${candidate}"
      return 0
    fi
  done
  log "building proxy-os example tunnel_routes"
  if [[ "$(id -u)" -eq 0 && -n "${SUDO_USER:-}" ]]; then
    sudo -u "${SUDO_USER}" --preserve-env=PATH,HOME,CARGO_HOME,RUSTUP_HOME,CARGO_TARGET_DIR \
      bash -lc "cd \"${ROOT}\" && cargo build -p proxy-os --example tunnel_routes"
  else
    (
      cd "${ROOT}"
      cargo build -p proxy-os --example tunnel_routes
    )
  fi
  for candidate in \
    "${target_root}/debug/examples/tunnel_routes" \
    "${ROOT}/target/debug/examples/tunnel_routes"; do
    if is_native_exe "${candidate}"; then
      TUNNEL_ROUTES_BIN="${candidate}"
      return 0
    fi
  done
  die "tunnel_routes example missing after build"
}

find_xray_bin() {
  local candidate
  if [[ -n "${FRACTURE_XRAY:-}" && -x "${FRACTURE_XRAY}" ]]; then
    XRAY_BIN="${FRACTURE_XRAY}"
    return 0
  fi
  while IFS= read -r candidate; do
    if [[ -x "${candidate}" ]]; then
      XRAY_BIN="${candidate}"
      return 0
    fi
  done < <(find "${ROOT}/target/xray" -maxdepth 2 -type f -name xray 2>/dev/null || true)
  if command -v xray >/dev/null 2>&1; then
    XRAY_BIN="$(command -v xray)"
    return 0
  fi
  return 1
}

find_service_bin() {
  local candidate
  for candidate in \
    "${ROOT}/target/debug/fracture-service" \
    "${ROOT}/target/release/fracture-service"; do
    if [[ -x "${candidate}" ]]; then
      SERVICE_BIN="${candidate}"
      return 0
    fi
  done
  return 1
}

prepare_work() {
  WORK="$(mktemp -d /tmp/fracture-be12.XXXXXX)"
  mkdir -p "${WORK}/etc" "${WORK}/state" "${WORK}/logs"
  printf 'nameserver 9.9.9.9\n' >"${WORK}/etc/resolv.conf"
  IPC_SOCK="${WORK}/fracture.sock"
}

create_client_ns_physical_and_tun() {
  prepare_netns_resolv "${NS_CLIENT}"
  ip netns add "${NS_CLIENT}"
  ns "${NS_CLIENT}" ip link set lo up
  ns "${NS_CLIENT}" ip link add "${PHYS_A}" type veth peer name "${PHYS_B}"
  ns "${NS_CLIENT}" ip addr add "${PHYS_LOCAL}/24" dev "${PHYS_A}"
  ns "${NS_CLIENT}" ip addr add "${PHYS_PEER}/24" dev "${PHYS_B}"
  ns "${NS_CLIENT}" ip link set "${PHYS_A}" up
  ns "${NS_CLIENT}" ip link set "${PHYS_B}" up
  ns "${NS_CLIENT}" ip route add default via "${PHYS_PEER}" dev "${PHYS_A}"
  ns "${NS_CLIENT}" ip tuntap add dev "${TUN_NAME}" mode tun
  ns "${NS_CLIENT}" ip addr add "${TUN_ADDR}/30" dev "${TUN_NAME}"
  ns "${NS_CLIENT}" ip link set "${TUN_NAME}" up
}

# Real mid-apply failure: routes are installed first, then the DNS write hits an
# immutable ns resolv.conf and fails. apply must roll its own routes back.
mid_apply_failure() {
  local snap="$1"
  local target="/etc/netns/${NS_CLIENT}/resolv.conf"
  chattr +i "${target}" || die "chattr +i ${target} failed (need ext4/xfs /etc)"
  local rc=0
  ns "${NS_CLIENT}" env FRACTURE_STATE_DIR="${WORK}/state" \
    "${TUNNEL_ROUTES_BIN}" apply \
    --tun "${TUN_NAME}" \
    --server "${FAKE_SERVER}" \
    --dns 1.1.1.1 \
    --dns-backend "${DNS_BACKEND}" \
    --snapshot "${snap}" || rc=$?
  chattr -i "${target}" || true
  [[ "${rc}" -ne 0 ]] || die "mid_apply: apply unexpectedly succeeded"
  snapshot_ns "${NS_CLIENT}" "${WORK}/after-mid-apply.txt"
  diff_snapshots "${WORK}/before.txt" "${WORK}/after-mid-apply.txt" "mid_apply rollback" \
    || die "mid_apply: apply left the ns changed after failing"
  die "injected failure at mid_apply (apply failed rc=${rc}, ns rolled back)"
}

run_routes_only() {
  find_tunnel_routes_bin
  create_client_ns_physical_and_tun
  fail_at ns_create
  snapshot_ns "${NS_CLIENT}" "${WORK}/before.txt"

  local snap="${WORK}/tunnel-snapshot.json"

  fail_at before_apply
  if [[ "${FAIL_AT}" == "mid_apply" ]]; then
    mid_apply_failure "${snap}" # always exits via die
  fi
  log "apply #1 tun=${TUN_NAME} server=${FAKE_SERVER}"
  ns "${NS_CLIENT}" env FRACTURE_STATE_DIR="${WORK}/state" \
    "${TUNNEL_ROUTES_BIN}" apply \
    --tun "${TUN_NAME}" \
    --server "${FAKE_SERVER}" \
    --dns 1.1.1.1 \
    --dns-backend "${DNS_BACKEND}" \
    --snapshot "${snap}"

  ns "${NS_CLIENT}" ip -4 route show | grep -q '0.0.0.0/1' \
    || die "apply did not install 0.0.0.0/1 via tun"
  ns "${NS_CLIENT}" grep -q '1.1.1.1' /etc/resolv.conf \
    || die "apply did not write tunnel DNS"
  fail_at after_apply

  log "apply #2 (idempotent)"
  ns "${NS_CLIENT}" env FRACTURE_STATE_DIR="${WORK}/state" \
    "${TUNNEL_ROUTES_BIN}" apply \
    --tun "${TUN_NAME}" \
    --server "${FAKE_SERVER}" \
    --dns 1.1.1.1 \
    --dns-backend "${DNS_BACKEND}" \
    --snapshot "${snap}"
  fail_at after_apply2

  log "restore"
  ns "${NS_CLIENT}" env FRACTURE_STATE_DIR="${WORK}/state" \
    "${TUNNEL_ROUTES_BIN}" restore --dns-backend "${DNS_BACKEND}" --snapshot "${snap}"
  fail_at after_restore

  snapshot_ns "${NS_CLIENT}" "${WORK}/after.txt"
  diff_snapshots "${WORK}/before.txt" "${WORK}/after.txt" "routes-only restore"
}

write_echo_and_dns() {
  cat >"${WORK}/echo_server.py" <<'PY'
from http.server import BaseHTTPRequestHandler, HTTPServer
import os

HOST = os.environ.get("ECHO_BIND", "198.51.100.80")
PORT = int(os.environ.get("ECHO_PORT", "80"))


class Handler(BaseHTTPRequestHandler):
    def do_GET(self) -> None:
        body = self.client_address[0].encode("ascii")
        self.send_response(200)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_args) -> None:
        return


HTTPServer((HOST, PORT), Handler).serve_forever()
PY

  cat >"${WORK}/dns_server.py" <<'PY'
import os
import socket
import struct

BIND = os.environ.get("DNS_BIND", "198.51.100.80")
NAME = os.environ.get("DNS_NAME", "testhost.fracture")
ANSWER = os.environ.get("DNS_ANSWER", "198.51.100.80")
LOG = os.environ.get("DNS_LOG", "")


def encode_name(name: str) -> bytes:
    out = bytearray()
    for label in name.rstrip(".").split("."):
        raw = label.encode("ascii")
        out.append(len(raw))
        out.extend(raw)
    out.append(0)
    return bytes(out)


def parse_qname(payload: bytes, offset: int) -> tuple[str, int]:
    labels: list[str] = []
    jumped = False
    pos = offset
    hops = 0
    while hops < 16:
        hops += 1
        if pos >= len(payload):
            break
        length = payload[pos]
        if length == 0:
            if not jumped:
                pos += 1
            break
        if length & 0xC0 == 0xC0:
            if pos + 1 >= len(payload):
                break
            pointer = ((length & 0x3F) << 8) | payload[pos + 1]
            if not jumped:
                pos += 2
                jumped = True
            pos = pointer
            continue
        pos += 1
        labels.append(payload[pos : pos + length].decode("ascii", "replace"))
        pos += length
    return ".".join(labels).lower(), pos


def main() -> None:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind((BIND, 53))
    qname_wire = encode_name(NAME)
    answer_ip = socket.inet_aton(ANSWER)
    while True:
        data, addr = sock.recvfrom(512)
        if len(data) < 12:
            continue
        qname, qend = parse_qname(data, 12)
        if LOG:
            with open(LOG, "a", encoding="utf-8") as fh:
                fh.write(f"{addr[0]} {qname}\n")
        if qname.rstrip(".") != NAME.rstrip("."):
            continue
        header = struct.pack(
            "!HHHHHH",
            struct.unpack("!H", data[:2])[0],
            0x8180,
            1,
            1,
            0,
            0,
        )
        question = data[12:qend] + data[qend : qend + 4]
        answer = qname_wire + struct.pack("!HHIH", 1, 1, 30, 4) + answer_ip
        sock.sendto(header + question + answer, addr)


if __name__ == "__main__":
    main()
PY
}

create_full_topology() {
  prepare_netns_resolv "${NS_CLIENT}"
  prepare_netns_resolv "${NS_SERVER}"
  ip netns add "${NS_CLIENT}"
  ip netns add "${NS_SERVER}"
  ns "${NS_CLIENT}" ip link set lo up
  ns "${NS_SERVER}" ip link set lo up

  ip link add "${VETH_C}" type veth peer name "${VETH_S}"
  ip link set "${VETH_C}" netns "${NS_CLIENT}"
  ip link set "${VETH_S}" netns "${NS_SERVER}"
  ns "${NS_CLIENT}" ip addr add "${CLIENT_IP}/24" dev "${VETH_C}"
  ns "${NS_SERVER}" ip addr add "${SERVER_IP}/24" dev "${VETH_S}"
  ns "${NS_CLIENT}" ip link set "${VETH_C}" up
  ns "${NS_SERVER}" ip link set "${VETH_S}" up
  ns "${NS_CLIENT}" ip route add default via "${SERVER_IP}" dev "${VETH_C}"

  ns "${NS_SERVER}" ip addr add "${ECHO_IP}/32" dev lo
}

start_server_side() {
  write_echo_and_dns
  find_xray_bin || die "xray binary not found (build with ./build/xray/build.sh)"

  ns "${NS_SERVER}" env ECHO_BIND="${ECHO_IP}" ECHO_PORT=80 \
    python3 "${WORK}/echo_server.py" >"${WORK}/echo.log" 2>&1 &
  echo $! >"${WORK}/echo.pid"

  ns "${NS_SERVER}" env DNS_BIND="${ECHO_IP}" DNS_NAME="${DNS_NAME}" DNS_ANSWER="${ECHO_IP}" \
    DNS_LOG="${WORK}/dns.log" \
    python3 "${WORK}/dns_server.py" >"${WORK}/dns-server.log" 2>&1 &
  echo $! >"${WORK}/dns.pid"

  ns "${NS_SERVER}" "${XRAY_BIN}" run -c "${ROOT}/build/xray/fixtures/vless-server.json" \
    >"${WORK}/xray-server.log" 2>&1 &
  echo $! >"${WORK}/xray-server.pid"

  if ! poll_until "VLESS accept" 40 \
    ns "${NS_CLIENT}" python3 -c "import socket; s=socket.create_connection(('${SERVER_IP}',443),1); s.close()"; then
    die "VLESS server did not accept on ${SERVER_IP}:443 (see ${WORK}/xray-server.log)"
  fi
}

start_service() {
  find_service_bin || die "fracture-service not found; cargo build -p proxy-service"
  mkdir -p "${WORK}/etc-fracture"
  [[ -f "${TUN_FIXTURE}" ]] || die "missing tun fixture ${TUN_FIXTURE}"
  cp "${TUN_FIXTURE}" "${WORK}/etc-fracture/vless-client-tun.json"
  # Path wired for BE-10 Connect{mode:tunnel}. connection_mode stays proxy
  # until BE-10; do not treat this overlay as enabling full tunnel.
  cat >"${WORK}/etc-fracture/config.toml" <<EOF
# BE-12 e2e overlay — service still owns the real schema.
# FRACTURE_CONFIG points here so the isolated ns never touches host files.
xray_config_path = "${WORK}/etc-fracture/vless-client-tun.json"
connection_mode = "proxy"
EOF

  ns "${NS_CLIENT}" env \
    FRACTURE_TUNNEL_DNS_BACKEND="${DNS_BACKEND}" \
    FRACTURE_IPC="${IPC_SOCK}" \
    FRACTURE_CONFIG="${WORK}/etc-fracture/config.toml" \
    FRACTURE_STATE_DIR="${WORK}/state" \
    FRACTURE_XRAY="${XRAY_BIN}" \
    "${SERVICE_BIN}" >"${WORK}/service.log" 2>&1 &
  echo $! >"${WORK}/service.pid"

  if ! poll_until "IPC" 40 ipc_ready; then
    die "fracture-service did not open IPC at ${IPC_SOCK} (see ${WORK}/service.log)"
  fi
}

ipc_ready() {
  python3 "${IPC_CLIENT}" --endpoint "${IPC_SOCK}" --timeout 2 status >/dev/null 2>&1
}

ipc() {
  python3 "${IPC_CLIENT}" --endpoint "${IPC_SOCK}" "$@"
}

assert_tunnel_http() {
  local body
  body="$(ns "${NS_CLIENT}" curl --noproxy '*' --max-time 8 -fsS "http://${ECHO_IP}/" || true)"
  if [[ "${body}" != "${ECHO_IP}" && "${body}" != "${SERVER_IP}" ]]; then
    die "echo caller IP='${body}' expected server-side ${ECHO_IP} or ${SERVER_IP} (tunnel OFF or leak)"
  fi
  if [[ "${body}" == "${CLIENT_IP}" ]]; then
    die "echo saw client veth IP ${CLIENT_IP} — traffic bypassed the tunnel"
  fi
  log "HTTP echo via tunnel: caller=${body}"
}

tun_src_ip() {
  ns "${NS_CLIENT}" ip -4 -o addr show dev "${TUN_NAME}" 2>/dev/null \
    | awk '{print $4}' \
    | cut -d/ -f1 \
    | head -1
}

# query_dns <source-ip|-> : "-" = no forced source (kernel picks per routing).
query_dns() {
  local src="$1"
  ns "${NS_CLIENT}" python3 - "${DNS_NAME}" "${ECHO_IP}" "${src}" <<'PY'
import socket, struct, sys
name, server, src = sys.argv[1], sys.argv[2], sys.argv[3]

def encode_name(qname: str) -> bytes:
    out = bytearray()
    for label in qname.rstrip(".").split("."):
        raw = label.encode("ascii")
        out.append(len(raw))
        out.extend(raw)
    out.append(0)
    return bytes(out)

q = struct.pack("!HHHHHH", 0x1234, 0x0100, 1, 0, 0, 0) + encode_name(name) + struct.pack("!HH", 1, 1)
sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sock.settimeout(3)
if src != "-":
    sock.bind((src, 0))
sock.sendto(q, (server, 53))
data, _ = sock.recvfrom(512)
if len(data) < 12:
    raise SystemExit("short DNS reply")
print(socket.inet_ntoa(data[-4:]))
PY
}

dns_log_count() {
  if [[ -f "${WORK}/dns.log" ]]; then
    wc -l <"${WORK}/dns.log" | tr -d ' '
  else
    echo 0
  fi
}

# Source of the last DNS_NAME query logged after line <offset>; empty if none.
dns_logged_source_since() {
  local offset="$1"
  [[ -f "${WORK}/dns.log" ]] || return 0
  tail -n "+$((offset + 1))" "${WORK}/dns.log" \
    | awk -v n="${DNS_NAME}" '$2 == n { s=$1 } END { print s }'
}

assert_tunnel_dns() {
  local src="" answer="" logged="" offset=""
  # Source address is chosen by the kernel from routing (tun default), not
  # forced: forcing the tun IP made the check pass whenever the tun merely existed.
  offset="$(dns_log_count)"
  answer="$(query_dns -)" || die "DNS query through tunnel failed"
  [[ "${answer}" == "${ECHO_IP}" ]] || die "DNS through tunnel failed: '${answer}'"
  logged="$(dns_logged_source_since "${offset}")"
  [[ -n "${logged}" ]] || die "DNS server log has no new ${DNS_NAME} query"
  if [[ "${logged}" != "${ECHO_IP}" && "${logged}" != "${SERVER_IP}" ]]; then
    die "DNS source '${logged}' not tunnel egress (${ECHO_IP}|${SERVER_IP}) — query bypassed the tunnel"
  fi
  src="$(tun_src_ip || true)"
  log "DNS through tunnel: answer=${answer} source=${logged} tun=${src:-none}"
}

# After disconnect: an unforced query must fail, or reach the server with the
# client's own veth address. It must never arrive via tunnel egress, and a
# vanished tun must not make this pass vacuously.
assert_dns_fails_disconnected() {
  local logged="" offset=""
  offset="$(dns_log_count)"
  if query_dns - >/dev/null 2>&1; then
    logged="$(dns_logged_source_since "${offset}")"
    [[ -n "${logged}" ]] || die "DNS negative control: reply received but server logged nothing"
    [[ "${logged}" == "${CLIENT_IP}" ]] \
      || die "DNS negative control: source '${logged}' != ${CLIENT_IP} — still tunneled after disconnect"
    log "DNS negative control: direct query logged with source ${logged}"
  else
    log "DNS negative control: unforced query failed as expected"
  fi
}

assert_restored() {
  local label="$1"
  snapshot_ns "${NS_CLIENT}" "${WORK}/after-${label}.txt"
  diff_snapshots "${WORK}/before.txt" "${WORK}/after-${label}.txt" "${label}"
}

run_full() {
  find_xray_bin || die "xray binary not found (build with ./build/xray/build.sh)"
  create_full_topology
  start_server_side
  snapshot_ns "${NS_CLIENT}" "${WORK}/before.txt"
  start_service

  local connect_out=""
  local connect_rc=0
  set +e
  connect_out="$(ipc connect --mode tunnel 2>&1)"
  connect_rc=$?
  set -e
  if [[ "${connect_rc}" -ne 0 ]]; then
    if printf '%s' "${connect_out}" | grep -qi 'unsupported'; then
      die "Connect{mode:tunnel} is unsupported — BE-10 not landed. CI must use --mode routes-only."
    fi
    printf '%s\n' "${connect_out}" >&2
    die "connect --mode tunnel failed"
  fi

  assert_tunnel_http
  assert_tunnel_dns

  log "scenario: disconnect"
  ipc disconnect >/dev/null
  poll_until "restore-after-disconnect" 32 ns_routes_match_before \
    || die "routes did not restore after disconnect"
  assert_dns_fails_disconnected
  assert_restored "disconnect"

  log "scenario: reconnect then kill recorded client xray"
  ipc connect --mode tunnel >/dev/null
  assert_tunnel_http
  record_client_xray_pids
  kill_recorded_client_xray
  poll_until "restore-after-xray-kill" 60 ns_routes_match_before \
    || die "routes did not restore after xray kill"
  assert_restored "xray-crash"

  log "scenario: reconnect then SIGTERM service"
  ipc connect --mode tunnel >/dev/null
  assert_tunnel_http
  if [[ -f "${WORK}/service.pid" ]]; then
    kill -TERM "$(cat "${WORK}/service.pid")" 2>/dev/null || true
    poll_until "service-exit" 32 service_dead || true
  fi
  poll_until "restore-after-sigterm" 32 ns_routes_match_before \
    || die "routes did not restore after service SIGTERM"
  assert_restored "service-sigterm"
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --mode)
        [[ $# -ge 2 ]] || die "--mode requires routes-only|full"
        MODE="$2"
        shift 2
        ;;
      -h | --help)
        usage
        exit 0
        ;;
      *)
        die "unknown argument $1"
        ;;
    esac
  done
  case "${MODE}" in
    routes-only | full) ;;
    *) die "unknown --mode ${MODE}" ;;
  esac
}

main() {
  parse_args "$@"
  require_root_linux
  prepare_work
  trap cleanup EXIT
  # Signals must leave a non-zero rc so cleanup keeps WORK for diagnosis.
  trap 'FAILED=1; exit 130' INT
  trap 'FAILED=1; exit 143' TERM
  HOST_BEFORE="${WORK}/host-before.txt"
  snapshot_host "${HOST_BEFORE}"

  log "mode=${MODE} work=${WORK} FAIL_AT=${FAIL_AT:-}"
  case "${MODE}" in
    routes-only) run_routes_only ;;
    full) run_full ;;
  esac
  log "PASS mode=${MODE}"
}

main "$@"
