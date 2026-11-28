#!/usr/bin/env bash
# Dev-only Android OFF↔ON soak for BE-05.
# Requires a running Fracture activity and known toggle tap coordinates.
set -euo pipefail

SERIAL="${ANDROID_SERIAL:-}"
ADB=(adb)
if [[ -n "$SERIAL" ]]; then
  ADB=(adb -s "$SERIAL")
fi

X="${TOGGLE_X:-540}"
Y="${TOGGLE_Y:-960}"
ROUNDS="${ROUNDS:-20}"
SPACING_S="${SPACING_S:-1}"
LOG_DIR="${LOG_DIR:-/tmp/fracture-be05-soak}"
PACKAGE="${PACKAGE:-io.fracture.client}"

mkdir -p "$LOG_DIR"

if ! "${ADB[@]}" devices | awk 'NR>1 && $2=="device" {found=1} END {exit !found}'; then
  echo "android-toggle-soak: no adb device attached" >&2
  exit 1
fi

echo "soak: rounds=$ROUNDS spacing=${SPACING_S}s tap=${X},${Y} package=$PACKAGE"
"${ADB[@]}" logcat -c || true
"${ADB[@]}" logcat -b crash -b main -v threadtime >"$LOG_DIR/logcat-threadtime.txt" &
LOGCAT_PID=$!
trap 'kill "$LOGCAT_PID" 2>/dev/null || true' EXIT

for ((i = 1; i <= ROUNDS; i++)); do
  echo "round $i/$ROUNDS ON"
  "${ADB[@]}" shell input tap "$X" "$Y"
  sleep "$SPACING_S"
  echo "round $i/$ROUNDS OFF"
  "${ADB[@]}" shell input tap "$X" "$Y"
  sleep "$SPACING_S"
done

echo "---- tun interfaces ----"
"${ADB[@]}" shell ip link | grep tun || echo "(no tun)"

echo "---- crash markers ----"
if grep -E 'panic:|fatal error:|fdsan|ForegroundServiceDidNotStartInTimeException|ANR in' \
  "$LOG_DIR/logcat-threadtime.txt"; then
  echo "FAIL: crash/ANR markers present — see $LOG_DIR/logcat-threadtime.txt" >&2
  exit 2
fi

echo "PASS: no crash/ANR markers in captured logcat ($LOG_DIR)"
