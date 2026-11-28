#!/usr/bin/env bash
# BE-12: macOS admin tunnel smoke.
#
# Full (installed service, admin):
#   sudo ./scripts/dev/tunnel/smoke-macos.sh --server <egress-ip> [--scenario all]
#   Snapshots netstat/scutil BEFORE/AFTER. Drives IPC connect --mode tunnel.
#   Asserts curl --noproxy '*' https://ifconfig.me equals --server.
#   Scenarios: connect, crash (kill -9 the recorded xray child + 10s), stop, switch (manual).
#   The initial fracture-service state is recorded and restored (plus a
#   best-effort disconnect) on every exit path. No global pkill.
#
# CI (BE-09 apply/restore only; last step so a failed restore cannot starve prior jobs):
#   ./scripts/dev/tunnel/smoke-macos.sh --ci-routes-only
#
# Offline (no root, any host): ./scripts/dev/tunnel/smoke-macos.sh --self-check
set -Eeuo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
IPC_CLIENT="${ROOT}/scripts/dev/tools/ipc-client.py"
SERVER_IP=""
SCENARIO="all"
CI_ROUTES_ONLY=0
WAIT_AFTER_KILL_S=10
WORK=""
XRAY_PID=""
SELF_CHECK=0
SERVICE_LABEL="system/fracture-service"
SERVICE_INITIAL=""   # absent | running | stopped
SERVICE_RECORDED_PID=""
IPC_TOUCHED=0

usage() {
  cat <<'EOF'
usage:
  tunnel-smoke-macos.sh --server <egress-ip> [--scenario all|connect|crash|stop|switch]
  tunnel-smoke-macos.sh --ci-routes-only
  tunnel-smoke-macos.sh --self-check
EOF
}

log() { printf 'be12-macos: %s\n' "$*"; }
die() { printf 'be12-macos: ERROR: %s\n' "$*" >&2; exit 1; }

require_darwin() {
  [[ "$(uname -s)" == "Darwin" ]] || die "macOS only"
}

normalize_netstat() {
  # Drop only ARP / cloned rows (flags W = WASCLONED, LLINFO) and the volatile
  # Expire column. inet6 and link#N rows are real routes and stay.
  awk '
    /^Internet/ { next }
    /^Routing tables/ { next }
    /^Destination/ { next }
    /LLINFO/ { next }
    $3 ~ /W/ { next }
    {
      if (NF >= 5) NF = 4
      gsub(/[[:space:]]+/, " ")
      sub(/^[[:space:]]+/, "")
      sub(/[[:space:]]+$/, "")
      if (length($0)) print
    }
  ' | sort
}

snapshot_net() {
  local dest="$1"
  {
    echo '### netstat inet'
    netstat -rn -f inet | normalize_netstat
    echo '### netstat inet6'
    netstat -rn -f inet6 | normalize_netstat
    echo '### scutil dns'
    scutil --dns
  } >"${dest}"
}

diff_or_fail() {
  local before="$1"
  local after="$2"
  local label="$3"
  if ! diff -u "${before}" "${after}"; then
    die "route/DNS snapshot mismatch after ${label}"
  fi
  log "snapshot match after ${label}"
}

ipc() {
  python3 "${IPC_CLIENT}" "$@"
}

service_state() {
  local out=""
  if ! out="$(launchctl print "${SERVICE_LABEL}" 2>/dev/null)"; then
    echo absent
  elif printf '%s\n' "${out}" | grep -Eq '^[[:space:]]*state = running'; then
    echo running
  else
    echo stopped
  fi
}

service_pid() {
  launchctl print "${SERVICE_LABEL}" 2>/dev/null \
    | awk '$1 == "pid" && $2 == "=" { print $3; exit }'
}

# True when the PID's command basename equals the expected name.
pid_comm_is() {
  local pid="$1" want="$2" comm=""
  comm="$(ps -o comm= -p "${pid}" 2>/dev/null | sed 's/^[[:space:]]*//')"
  [[ "$(basename "${comm:-}")" == "${want}" ]]
}

kill_recorded() {
  local sig="$1" pid="$2" want="$3"
  [[ -n "${pid}" ]] || return 0
  if pid_comm_is "${pid}" "${want}"; then
    kill "-${sig}" "${pid}" 2>/dev/null || true
  else
    log "skip pid ${pid}: not ${want} (exited or PID reused)"
  fi
}

# xray children of the recorded service PID only.
record_xray_pids() {
  local svc="$1" pid=""
  [[ -n "${svc}" ]] || return 0
  for pid in $(pgrep -P "${svc}" 2>/dev/null || true); do
    if pid_comm_is "${pid}" xray; then
      printf '%s\n' "${pid}"
    fi
  done
}

restore_service_state() {
  [[ -n "${SERVICE_INITIAL}" ]] || return 0
  local now=""
  now="$(service_state)"
  [[ "${now}" != "${SERVICE_INITIAL}" ]] || return 0
  log "restoring service state ${now} -> ${SERVICE_INITIAL}"
  case "${SERVICE_INITIAL}" in
    running) launchctl kickstart "${SERVICE_LABEL}" >/dev/null 2>&1 || true ;;
    stopped) launchctl kill TERM "${SERVICE_LABEL}" >/dev/null 2>&1 || true ;;
    absent) ;;
  esac
}

cleanup() {
  local rc=$?
  trap - EXIT
  if [[ -n "${XRAY_PID}" ]]; then
    kill_recorded TERM "${XRAY_PID}" xray
  fi
  if [[ "${IPC_TOUCHED}" -eq 1 ]]; then
    ipc disconnect >/dev/null 2>&1 || true
  fi
  restore_service_state
  if [[ -n "${WORK}" && -d "${WORK}" && "${CI_ROUTES_ONLY}" -eq 1 ]]; then
    local bin=""
    for bin in "${ROOT}/target/debug/examples/tunnel_routes" "${ROOT}/target/release/examples/tunnel_routes"; do
      if [[ -x "${bin}" && -f "${WORK}/tunnel-snapshot.json" ]]; then
        "${bin}" restore --snapshot "${WORK}/tunnel-snapshot.json" >/dev/null 2>&1 || true
      fi
    done
  fi
  exit "${rc}"
}

find_xray() {
  local candidate
  if [[ -n "${FRACTURE_XRAY:-}" && -x "${FRACTURE_XRAY}" ]]; then
    printf '%s\n' "${FRACTURE_XRAY}"
    return 0
  fi
  while IFS= read -r candidate; do
    if [[ -x "${candidate}" ]]; then
      printf '%s\n' "${candidate}"
      return 0
    fi
  done < <(find "${ROOT}/target/xray" -maxdepth 2 -type f -name xray 2>/dev/null || true)
  if command -v xray >/dev/null 2>&1; then
    command -v xray
    return 0
  fi
  return 1
}

find_tunnel_routes() {
  local candidate
  for candidate in \
    "${ROOT}/target/debug/examples/tunnel_routes" \
    "${ROOT}/target/release/examples/tunnel_routes"; do
    if [[ -x "${candidate}" ]]; then
      printf '%s\n' "${candidate}"
      return 0
    fi
  done
  if [[ "$(id -u)" -eq 0 && -n "${SUDO_USER:-}" ]]; then
    sudo -u "${SUDO_USER}" --preserve-env=PATH,HOME,CARGO_HOME,RUSTUP_HOME \
      bash -lc "cd \"${ROOT}\" && cargo build -p proxy-os --example tunnel_routes"
  elif [[ "$(id -u)" -eq 0 ]]; then
    die "tunnel_routes example missing; build as the repo user before sudo"
  else
    (
      cd "${ROOT}"
      cargo build -p proxy-os --example tunnel_routes
    )
  fi
  printf '%s\n' "${ROOT}/target/debug/examples/tunnel_routes"
}

hold_config() {
  cat <<'JSON'
{
  "log": { "loglevel": "warning" },
  "inbounds": [
    {
      "tag": "tun-hold",
      "protocol": "tun",
      "settings": { "name": "utun10", "MTU": 1500 }
    }
  ],
  "outbounds": [{ "protocol": "blackhole", "tag": "block" }]
}
JSON
}

list_utun() {
  ifconfig -l | tr ' ' '\n' | grep -E '^utun[0-9]+' | sort
}

wait_new_utun() {
  local before="$1"
  local attempt iface
  for attempt in $(seq 1 40); do
    log "wait utun ${attempt}/40"
    while IFS= read -r iface; do
      if ! printf '%s\n' "${before}" | grep -qx "${iface}"; then
        printf '%s\n' "${iface}"
        return 0
      fi
    done < <(list_utun)
    sleep 0.25
  done
  return 1
}

assert_egress() {
  local seen
  seen="$(curl --noproxy '*' --max-time 20 -fsS https://ifconfig.me || true)"
  seen="${seen//$'\n'/}"
  [[ -n "${seen}" ]] || die "ifconfig.me returned empty"
  [[ "${seen}" == "${SERVER_IP}" ]] || die "egress IP '${seen}' != configured server '${SERVER_IP}'"
  log "egress ${seen} matches --server"
}

run_ci_routes_only() {
  [[ "$(id -u)" -eq 0 ]] || die "--ci-routes-only needs root to apply routes"
  local xray bin before_ifaces tun
  xray="$(find_xray)" || die "xray binary not found; build with ./build/xray/build.sh"
  bin="$(find_tunnel_routes)"
  [[ -x "${bin}" ]] || die "tunnel_routes example missing"

  hold_config >"${WORK}/tun-hold.json"
  before_ifaces="$(list_utun || true)"
  "${xray}" run -c "${WORK}/tun-hold.json" >"${WORK}/xray-hold.log" 2>&1 &
  XRAY_PID=$!
  tun="$(wait_new_utun "${before_ifaces}")" || die "xray did not create a utun (see ${WORK}/xray-hold.log)"
  log "xray created ${tun}"

  snapshot_net "${WORK}/before.txt"
  "${bin}" apply --tun "${tun}" --server 203.0.113.5 --snapshot "${WORK}/tunnel-snapshot.json"
  "${bin}" restore --snapshot "${WORK}/tunnel-snapshot.json"
  snapshot_net "${WORK}/after.txt"
  local hold_pid="${XRAY_PID}"
  XRAY_PID=""
  if [[ -n "${hold_pid}" ]]; then
    kill "${hold_pid}" 2>/dev/null || true
    wait "${hold_pid}" 2>/dev/null || true
  fi
  diff_or_fail "${WORK}/before.txt" "${WORK}/after.txt" "ci-routes-only restore"
}

prompt_switch() {
  if [[ ! -t 0 ]]; then
    log "SKIP network-switch: no TTY (manual Wi-Fi↔Ethernet). Record in docs/development/manual-testing.md"
    return 0
  fi
  printf 'be12-macos: switch Wi-Fi↔Ethernet now, then press Enter...'
  read -r _
  log "network-switch step acknowledged (operator fills tunnel-matrix.md)"
}

run_full_smoke() {
  [[ "$(id -u)" -eq 0 ]] || die "full smoke needs admin (sudo)"
  [[ -n "${SERVER_IP}" ]] || die "--server <egress-ip> is required"
  command -v python3 >/dev/null || die "python3 required"
  command -v curl >/dev/null || die "curl required"

  SERVICE_INITIAL="$(service_state)"
  log "initial service state: ${SERVICE_INITIAL}"
  snapshot_net "${WORK}/before.txt"

  run_one() {
    local name="$1" pid=""
    log "scenario ${name}: connect"
    IPC_TOUCHED=1
    ipc connect --mode tunnel >/dev/null
    SERVICE_RECORDED_PID="$(service_pid || true)"
    assert_egress
    case "${name}" in
      connect)
        ipc disconnect >/dev/null
        sleep 2
        ;;
      crash)
        local xp=""
        xp="$(record_xray_pids "${SERVICE_RECORDED_PID}")"
        [[ -n "${xp}" ]] || die "no xray child of service pid '${SERVICE_RECORDED_PID}' to kill"
        for pid in ${xp}; do
          kill_recorded 9 "${pid}" xray
        done
        sleep "${WAIT_AFTER_KILL_S}"
        ;;
      stop)
        if [[ "$(service_state)" != "absent" ]]; then
          launchctl kickstart -k "${SERVICE_LABEL}" || true
        else
          kill_recorded TERM "${SERVICE_RECORDED_PID}" fracture-service
        fi
        sleep 3
        ;;
      switch)
        prompt_switch
        ipc disconnect >/dev/null || true
        ;;
    esac
    snapshot_net "${WORK}/after-${name}.txt"
    echo "----- diff after ${name} -----"
    diff -u "${WORK}/before.txt" "${WORK}/after-${name}.txt" || true
    diff_or_fail "${WORK}/before.txt" "${WORK}/after-${name}.txt" "${name}"
  }

  case "${SCENARIO}" in
    all)
      run_one connect
      run_one crash
      run_one stop
      run_one switch
      ;;
    connect | crash | stop | switch)
      run_one "${SCENARIO}"
      ;;
    *)
      die "unknown --scenario ${SCENARIO}"
      ;;
  esac
}

# Offline: the normalizer must keep real routes (inet6, link#N), drop ARP /
# cloned noise, and a mutation must produce a NON-empty diff. A normalizer
# that swallowed everything would make every restore check pass vacuously.
self_check() {
  local dir
  dir="$(mktemp -d /tmp/fracture-be12-macos-selfcheck.XXXXXX)"
  cat >"${dir}/before.txt" <<'FIXTURE'
Routing tables

Internet:
Destination        Gateway            Flags               Netif Expire
default            192.168.1.1        UGScg                 en0
192.168.1/24       link#6             UCS                   en0      !
192.168.1.1        aa:bb:cc:dd:ee:ff  UHLWIir               en0   1187
192.168.1.77       aa:bb:cc:dd:ee:01  UHLWI                 en0    900
FIXTURE
  cat >"${dir}/before6.txt" <<'FIXTURE'
Internet6:
Destination                             Gateway                         Flags           Netif Expire
default                                 fe80::1%en0                     UGcg              en0
fe80::%utun0/64                         fe80::1                         UcI             utun0
fe80::1%en0                             aa:bb:cc:dd:ee:ff               UHLWIir           en0
FIXTURE
  # churn: ARP noise only -> diff must be empty.
  cp "${dir}/before.txt" "${dir}/churn.txt"
  printf '192.168.1.99        aa:bb:cc:dd:ee:02  UHLWIi                en0   1200\n' >>"${dir}/churn.txt"
  # applied (not restored): real route change -> diff must be non-empty.
  cp "${dir}/before.txt" "${dir}/applied.txt"
  printf '0/1                utun10             UCS                utun10\n' >>"${dir}/applied.txt"
  normalize_netstat <"${dir}/before.txt" >"${dir}/n-before.txt"
  normalize_netstat <"${dir}/churn.txt" >"${dir}/n-churn.txt"
  normalize_netstat <"${dir}/applied.txt" >"${dir}/n-applied.txt"
  normalize_netstat <"${dir}/before6.txt" >"${dir}/n-before6.txt"
  diff -u "${dir}/n-before.txt" "${dir}/n-churn.txt" || die "self-check: ARP churn leaked into the diff"
  if diff -q "${dir}/n-before.txt" "${dir}/n-applied.txt" >/dev/null; then
    die "self-check: applied routes produced an EMPTY diff (normalizer swallows real routes)"
  fi
  grep -q '^192.168.1/24 link#6 UCS en0$' "${dir}/n-before.txt" || die "self-check: link#N row was dropped"
  grep -q '^default fe80::1%en0 UGcg en0$' "${dir}/n-before6.txt" || die "self-check: inet6 default row was dropped"
  grep -q '^fe80::%utun0/64 fe80::1 UcI utun0$' "${dir}/n-before6.txt" || die "self-check: inet6 utun row was dropped"
  if grep -q 'aa:bb' "${dir}/n-before.txt" "${dir}/n-before6.txt"; then
    die "self-check: ARP row survived normalization"
  fi
  rm -rf "${dir}"
  log "self-check PASS"
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --server)
        SERVER_IP="$2"
        shift 2
        ;;
      --scenario)
        SCENARIO="$2"
        shift 2
        ;;
      --self-check)
        SELF_CHECK=1
        shift
        ;;
      --ci-routes-only)
        CI_ROUTES_ONLY=1
        shift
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
}

main() {
  parse_args "$@"
  if [[ "${SELF_CHECK}" -eq 1 ]]; then
    self_check
    exit 0
  fi
  require_darwin
  WORK="$(mktemp -d /tmp/fracture-be12-macos.XXXXXX)"
  trap cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  if [[ "${CI_ROUTES_ONLY}" -eq 1 ]]; then
    run_ci_routes_only
  else
    run_full_smoke
  fi
  log "PASS"
}

main "$@"
