#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
RUSTUP_BIN="$CARGO_HOME/bin/rustup"
CARGO_BIN="$CARGO_HOME/bin/cargo"

log() {
  printf '\n==> %s\n' "$*"
}

need_cmd() {
  command -v "$1" >/dev/null 2>&1
}

install_rustup() {
  if [ -x "$RUSTUP_BIN" ] || need_cmd rustup; then
    return
  fi

  log "Installing rustup"
  if ! need_cmd curl; then
    printf 'curl is required to install rustup.\n' >&2
    printf 'Install curl with your distro package manager, then re-run ./bootstrap.sh\n' >&2
    exit 1
  fi

  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
}

load_cargo_env() {
  export RUSTUP_HOME CARGO_HOME
  export PATH="$CARGO_HOME/bin:$PATH"

  if [ -f "$CARGO_HOME/env" ]; then
    # shellcheck disable=SC1090
    . "$CARGO_HOME/env"
  fi
}

install_rust_toolchains() {
  log "Installing Rust toolchains and BPF target"
  "$RUSTUP_BIN" toolchain install stable
  "$RUSTUP_BIN" default stable
  "$RUSTUP_BIN" toolchain install nightly
  "$RUSTUP_BIN" component add rust-src --toolchain nightly
}

install_bpf_linker() {
  log "Installing bpf-linker"
  "$CARGO_BIN" install bpf-linker --locked
}

build_workspace() {
  log "Building and testing userspace workspace"
  cd "$ROOT_DIR"
  "$CARGO_BIN" fmt --all
  "$CARGO_BIN" test
  "$CARGO_BIN" check
}

build_ebpf() {
  log "Building eBPF object"
  cd "$ROOT_DIR"
  "$CARGO_BIN" +nightly build \
    -Z build-std=core \
    --target-dir "$ROOT_DIR/target" \
    --target bpfel-unknown-none \
    --release \
    --manifest-path crates/cfos-ebpf/Cargo.toml
}

print_next_steps() {
  cat <<'EOF'

Bootstrap complete.

Run the proc backend:
  cargo run -p cfos-collector

Run the aya eBPF backend:
  sudo cargo run -p cfos-collector -- \
    --backend ebpf \
    --iface wlan0 \
    --ebpf-object target/bpfel-unknown-none/release/libcfos_ebpf.so

Run the X11 overlay:
  cargo run -p cfos-overlay

Change --iface wlan0 to your active interface if needed.
EOF
}

main() {
  install_rustup
  load_cargo_env

  if [ ! -x "$RUSTUP_BIN" ] || [ ! -x "$CARGO_BIN" ]; then
    printf 'rustup/cargo were not found under %s after installation.\n' "$CARGO_HOME/bin" >&2
    exit 1
  fi

  install_rust_toolchains
  install_bpf_linker
  build_workspace
  build_ebpf
  print_next_steps
}

main "$@"
