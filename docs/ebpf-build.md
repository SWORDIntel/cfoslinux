# eBPF Build Notes

The normal workspace excludes `crates/cfos-ebpf` so `cargo test` and
`cargo check` work on machines without the BPF Rust toolchain.

The userspace collector uses `aya = 0.13.1` because the current local compiler
is Rust 1.85 and aya 0.14 requires Rust 1.87. The eBPF crate pins matching
older aya-ebpf crates for the same reason.

To build the aya eBPF object, install a Rust toolchain that can target
`bpfel-unknown-none` and install `bpf-linker`.

Typical setup:

```bash
cargo install bpf-linker
rustup toolchain install nightly
rustup component add rust-src --toolchain nightly
```

Build the object:

```bash
cargo +nightly build \
  -Z build-std=core \
  --target bpfel-unknown-none \
  --release \
  --manifest-path crates/cfos-ebpf/Cargo.toml
```

A plain host `cargo check --manifest-path crates/cfos-ebpf/Cargo.toml` is not
expected to work for this `no_std` crate because prebuilt `core` uses the host
panic strategy. Use the BPF target command above.

Run the collector with aya:

```bash
sudo cargo run -p cfos-collector -- \
  --backend ebpf \
  --iface wlan0 \
  --ebpf-object target/bpfel-unknown-none/release/libcfos_ebpf.so
```

The collector expects:

- `count_ingress`: tc ingress classifier.
- `count_egress`: tc egress classifier.
- `STATS`: array map with one entry containing `rx_bytes` and `tx_bytes`.

The overlay stays unprivileged and keeps reading from
`/run/user/$UID/cfos/speed.sock`.
