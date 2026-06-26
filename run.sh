#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
EBPF_OBJECT="$ROOT_DIR/target/bpfel-unknown-none/release/libcfos_ebpf.so"

find_first_active_ethernet() {
  find /sys/class/net -maxdepth 1 -mindepth 1 -printf '%f\n' |
    sort |
    while IFS= read -r iface; do
      is_active_ethernet "$iface" || continue
      printf '%s\n' "$iface"
      return 0
    done
}

is_active_ethernet() {
  local iface="$1"
  [ "$iface" != "lo" ] || return 1
  [ -e "/sys/class/net/$iface/device" ] || return 1
  [ ! -d "/sys/class/net/$iface/wireless" ] || return 1
  [ "$(cat "/sys/class/net/$iface/type" 2>/dev/null || true)" = "1" ] || return 1
  [ "$(cat "/sys/class/net/$iface/operstate" 2>/dev/null || true)" = "up" ] || return 1
}

IFACE="${1:-$(find_first_active_ethernet)}"
if [ -z "${IFACE:-}" ]; then
  printf 'No active physical Ethernet interface found.\n' >&2
  exit 1
fi
if ! is_active_ethernet "$IFACE"; then
  printf 'Interface is not an active physical Ethernet device: %s\n' "$IFACE" >&2
  exit 1
fi

if [ ! -f "$EBPF_OBJECT" ]; then
  printf 'Missing eBPF object: %s\n' "$EBPF_OBJECT" >&2
  printf 'Run ./bootstrap.sh first.\n' >&2
  exit 1
fi

cd "$ROOT_DIR"
printf 'Using Ethernet interface: %s\n' "$IFACE"

sudo -v

cleanup() {
  if [ -n "${COLLECTOR_PID:-}" ]; then
    sudo kill "$COLLECTOR_PID" 2>/dev/null || true
    wait "$COLLECTOR_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT INT TERM

sudo env "PATH=$PATH" cargo run -q -p cfos-collector -- \
  --backend ebpf \
  --iface "$IFACE" \
  --ebpf-object "$EBPF_OBJECT" &
COLLECTOR_PID=$!

sleep 1
cargo run -q -p cfos-overlay
