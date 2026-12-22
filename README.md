# CfosLinux

A small Linux network speed overlay inspired by the classic compact blue
cFosSpeed desktop counter.

Upstream: <https://github.com/SWORDIntel/cfoslinux>

Current target:

- Rust workspace.
- Real traffic first through `/proc/net/dev`.
- aya `tc` eBPF backend after the overlay and collector path are proven.
- Bottom-right, always-on-top overlay.
- 250ms updates.
- `KB/s` display until `MB/s` makes sense.
- Click-through by default.
- Classic blue curved/glossy skin.

## Workspace

```text
crates/cfos-core       shared config, rate math, formatting, smoothing
crates/cfos-collector  traffic collector and future aya loader
crates/cfos-overlay    desktop overlay
config/cfos.toml       default config
```

## First Run Targets

```bash
cargo test
cargo run -p cfos-collector
cargo run -p cfos-overlay
```

The first implementation milestone is the unprivileged `/proc/net/dev` path.
The eBPF backend comes after the UI and IPC behavior are stable.

The current overlay MVP is X11-first. It uses the X Shape extension for the
curved widget bounds and click-through input region. Wayland layer-shell support
is still pending.

Collector options:

```bash
cargo run -p cfos-collector -- --iface wlan0
cargo run -p cfos-collector -- --socket /tmp/cfos-test.sock
sudo cargo run -p cfos-collector -- \
  --backend ebpf \
  --iface wlan0 \
  --ebpf-object target/bpfel-unknown-none/release/libcfos_ebpf.so
```

The aya backend is implemented in the collector, but it needs a compiled eBPF
object and the privileges required to attach `tc` classifiers. See
`docs/ebpf-build.md`.

## Naming

This is an independent project and is not affiliated with cFosSpeed.

SWORD-owned original source in this distribution is provided under the [SWORD Restricted Source Licence v1.2 (SRSL-1.2)](LICENSE). Valid licence grants for previously distributed copies remain unchanged. Third-party components retain their respective licences.
