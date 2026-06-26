# cfosspeed-style Linux Network Overlay Plan

## Goal

Build a small, minimally intrusive Linux desktop overlay that shows real-time network download and upload speed in the bottom-right corner of the screen.

The display should feel similar in spirit to cFosSpeed's compact up/down counter: always visible when wanted, easy to ignore, and focused only on live traffic numbers.

## Core Requirements

- Native Linux desktop overlay.
- Real network traffic, not simulated values.
- Bottom-right screen position by default.
- Update interval: 0.25 seconds.
- Display in `KB/s` until `MB/s` makes sense.
- Show both download and upload.
- Minimal visual footprint.
- Always-on-top.
- Click-through support, so the overlay does not block normal desktop interaction.
- Configurable opacity, font size, and interface selection later.

## Initial Display

```text
↓ 842 KB/s
↑  38 KB/s
```

When values are large enough:

```text
↓ 12.4 MB/s
↑  1.2 MB/s
```

Formatting rules:

- Use `KB/s` below `1024 KB/s`.
- Use `MB/s` at or above `1024 KB/s`.
- Use whole numbers for `KB/s`.
- Use one decimal place for `MB/s`.
- Use tabular or monospace digits to avoid distracting width changes.

## Architecture

Separate privileged traffic collection from the unprivileged overlay UI.

```text
kernel traffic
    ↓
eBPF program
    ↓
userspace collector
    ↓
Unix socket or shared local state
    ↓
unprivileged overlay UI
```

This keeps the display simple and avoids giving the UI unnecessary privileges.

## Traffic Collection

Preferred long-term approach:

- Use eBPF attached with `tc` ingress and egress hooks.
- Count received and transmitted bytes per selected network interface.
- Keep counters in a BPF map.
- Userspace collector reads counters and calculates byte deltas.
- Collector publishes current rates to the overlay.

Why `tc` first:

- Better fit than XDP for a desktop speed widget.
- Can observe ingress and egress at interface level.
- Less invasive than XDP.
- Practical for wired, Wi-Fi, and VPN-like interfaces.

Prototype approach:

- Start with `/proc/net/dev` or rtnetlink counters first.
- Use that to perfect overlay behavior, formatting, smoothing, and click-through.
- Replace or augment with eBPF once the UI is correct.

## Overlay UI

Behavior:

- Anchored to the bottom-right corner.
- Always on top.
- No taskbar entry.
- Transparent or semi-transparent background.
- Small two-line readout.
- Click-through mode enabled by default.
- Optional drag/reposition mode later, temporarily disabling click-through while configuring.

Visual direction:

- Classic cFosSpeed-style blue curved counter, not a generic dark rectangle.
- Compact glossy blue capsule/panel with rounded, curved edges.
- Slight vertical blue gradient: deeper blue edge, brighter cyan-blue center highlight.
- Subtle bevel or inner border so it reads like a small desktop gadget.
- White or very pale blue text with high contrast.
- Download and upload arrows or compact labels integrated into the panel.
- Numbers are the main focus.
- No large graph in the first version; keep it as a small guide/counter.
- Avoid a modern flat card look.

Wayland/X11 notes:

- On Wayland, prefer layer-shell support where available.
- On X11, use an override-redirect or always-on-top window with input shape support for click-through.
- Click-through implementation may differ by compositor.

## Click-Through Requirement

Click-through is a core feature, not a later polish item.

Expected behavior:

- Mouse clicks pass through the overlay to windows underneath.
- The overlay remains visible while non-interactive.
- A command, tray action, config file toggle, or hotkey can disable click-through for moving/configuring the widget.

Implementation options:

- X11: set an empty input shape region.
- Wayland: use compositor/layer-shell features where supported.
- Fallback: non-click-through mode with a clear limitation noted for unsupported compositors.

## Classic Blue Skin

The default skin should evoke the older cFosSpeed desktop counter:

```text
╭────────────╮
│ ↓ 842 KB/s │
│ ↑  38 KB/s │
╰────────────╯
```

Target feel:

- Small blue curved shell.
- Glossy highlight across the top or center.
- Rounded corners, likely `10px` to `14px` depending on final size.
- Thin bright rim plus darker outer edge.
- Tight internal padding.
- Tabular digits.
- Optional tiny status glow only if it does not increase visual noise.

Suggested starting palette:

```text
outer_edge = #083b78
deep_blue = #0a5eb8
mid_blue = #1689e8
highlight = #62c7ff
text = #f2fbff
shadow = #05264d
```

CSS-like shape target:

```text
border-radius: 12px;
background:
  linear-gradient(180deg, #62c7ff 0%, #1689e8 28%, #0a5eb8 70%, #083b78 100%);
border: 1px solid rgba(190, 235, 255, 0.75);
box-shadow:
  inset 0 1px 0 rgba(255,255,255,0.55),
  inset 0 -1px 2px rgba(0,20,60,0.55),
  0 1px 4px rgba(0,0,0,0.35);
```

Implementation note:

- Prefer drawing the skin in the overlay UI layer with CSS/theme styling or cairo/skia drawing.
- Do not use a screenshot or copied cFosSpeed asset.
- If exact nostalgia matters later, create an original bitmap skin inspired by the classic shape and colors.

## Chosen Stack

Use Rust + aya.

Main pieces:

- Rust workspace for all userspace code.
- `aya` for loading, attaching, and reading eBPF maps.
- `aya-ebpf` for the kernel-side eBPF program.
- `tc` classifier programs for ingress and egress byte accounting.
- GTK4 or a lightweight layer-shell-compatible Rust UI for the overlay.
- Unix domain socket for collector-to-overlay communication once the privileged boundary is split.

Fallback path:

- If a compositor makes overlay/click-through awkward, keep the Rust collector and swap only the UI layer.
- If aya becomes a blocker for `tc`, keep the same process design and replace only the collector backend with libbpf later.

## Rust Workspace Layout

Target structure:

```text
cfos/
├── Cargo.toml
├── PLAN.md
├── crates/
│   ├── cfos-core/
│   │   └── shared formatting, config, rate calculation, smoothing
│   ├── cfos-overlay/
│   │   └── unprivileged desktop overlay
│   ├── cfos-collector/
│   │   └── userspace traffic collector and aya loader
│   └── cfos-ebpf/
│       └── no_std aya eBPF programs
└── config/
    └── cfos.toml
```

Crate responsibilities:

- `cfos-core`: shared types such as `TrafficSample`, `RateSample`, config parsing, unit formatting, and rolling averages.
- `cfos-overlay`: reads rate samples and renders the bottom-right click-through widget.
- `cfos-collector`: starts with `/proc/net/dev`, then gains the aya `tc` loader.
- `cfos-ebpf`: contains the ingress/egress classifiers and BPF maps.

## Build Stages

1. Create the Rust workspace and shared core crate.
2. Implement unit formatting and rate calculation in `cfos-core`.
3. Create a tiny bottom-right overlay window using dummy values.
4. Add click-through behavior.
5. Add 0.25 second UI refresh.
6. Add real traffic reading using `/proc/net/dev` inside `cfos-collector`.
7. Wire the overlay to the collector while still running unprivileged.
8. Add smoothing over a short rolling window.
9. Add interface selection or automatic active-interface detection.
10. Split the app into privileged collector and unprivileged overlay processes.
11. Create `cfos-ebpf` with aya `tc` ingress and egress classifiers.
12. Add BPF maps for RX/TX byte counters.
13. Add aya loader code in `cfos-collector`.
14. Attach eBPF programs to the selected interface.
15. Replace `/proc/net/dev` with eBPF counters as the default backend.
16. Keep `/proc/net/dev` as a fallback backend.
17. Add config persistence.
18. Add autostart/systemd user service support.

## aya eBPF Plan

Use two `tc` classifier programs:

- `count_ingress`: attached to ingress, increments RX bytes.
- `count_egress`: attached to egress, increments TX bytes.

Initial map design:

```text
STATS: Array<TrafficCounters>

TrafficCounters:
  rx_bytes: u64
  tx_bytes: u64
```

The eBPF programs should do as little as possible:

- Read packet length.
- Atomically add packet length to the relevant counter.
- Return the normal `tc` action so traffic continues unchanged.

Userspace collector responsibilities:

- Load the compiled eBPF object.
- Ensure `clsact` exists on the target interface.
- Attach ingress and egress programs.
- Poll the map every 250ms or faster.
- Calculate deltas and rates in userspace.
- Publish rates to the overlay.
- Detach cleanly on exit.

## Process Boundary

Phase 1 can be one process:

```text
cfos-overlay
  ├── reads /proc/net/dev
  └── renders overlay
```

Phase 2 should split responsibilities:

```text
cfos-collector
  ├── privileged or capability-enabled
  ├── loads aya eBPF programs
  ├── calculates rates
  └── publishes samples over Unix socket

cfos-overlay
  ├── unprivileged
  ├── connects to collector socket
  └── renders click-through overlay
```

Suggested socket path:

```text
/run/user/$UID/cfos/speed.sock
```

Suggested sample format:

```json
{"rx_bps":862208,"tx_bps":38912,"interface":"wlan0","source":"ebpf"}
```

The wire format can start as newline-delimited JSON. If overhead ever matters, switch to a small binary struct later.

## Privileges

The overlay must not need elevated privileges.

The collector may need one of:

- root during development.
- Linux capabilities for installed builds.
- systemd service with appropriate privileges.

Likely capabilities:

```text
CAP_BPF
CAP_NET_ADMIN
CAP_PERFMON
CAP_SYS_RESOURCE
```

Exact requirements depend on kernel version, distro policy, and how aya loads/attaches the programs.

Development can start with:

```text
sudo ./target/debug/cfos-collector --iface wlan0 --backend ebpf
./target/debug/cfos-overlay
```

Installed flow should avoid running the overlay with privileges.

## First Implementation Pass

Build the non-eBPF path first:

```text
cfos-core:
  - config model
  - byte delta to rate calculation
  - KB/s and MB/s formatting
  - smoothing

cfos-overlay:
  - bottom-right window
  - classic blue curved cFosSpeed-style skin
  - click-through enabled
  - 250ms update loop

cfos-collector:
  - /proc/net/dev backend
  - active interface selection
```

Acceptance criteria:

- Runs without root.
- Shows real network speeds.
- Updates four times per second.
- Uses `KB/s` then `MB/s`.
- Sits bottom-right.
- Clicks pass through on the target display server.

## Second Implementation Pass

Add aya/eBPF:

```text
cfos-ebpf:
  - no_std aya-ebpf crate
  - tc ingress counter
  - tc egress counter
  - shared stats map

cfos-collector:
  - aya loader
  - interface attach/detach
  - map polling
  - socket publishing
  - /proc fallback
```

Acceptance criteria:

- Collector attaches to selected interface.
- RX/TX counters move under real traffic.
- Overlay receives samples from the collector.
- Collector exits without leaving broken qdisc/program state.
- `/proc/net/dev` fallback still works.

## Three-Agent Work Split

Use three agents with narrow ownership. Each agent should work through its own crate boundaries and agree on shared types through `cfos-core`.

### Agent 1: Core, Config, and Integration

Ownership:

- `crates/cfos-core`
- workspace `Cargo.toml`
- shared config file format
- shared data models
- rate calculation
- unit formatting
- smoothing
- integration tests for shared behavior

Responsibilities:

- Define `TrafficCounters`, `TrafficSample`, `RateSample`, and collector source enums.
- Implement byte delta to bytes-per-second conversion.
- Implement `KB/s` and `MB/s` formatting.
- Implement rolling smoothing for 250ms updates.
- Define the config schema and defaults.
- Keep API boundaries stable for the overlay and collector agents.

Deliverables:

- A compiling Rust workspace.
- Unit tests for formatting and rate calculation.
- A documented sample config at `config/cfos.toml`.

### Agent 2: Overlay UI

Ownership:

- `crates/cfos-overlay`
- desktop window behavior
- click-through behavior
- bottom-right positioning
- visual styling

Responsibilities:

- Build the tiny native overlay.
- Render download and upload values from `cfos-core` types.
- Update display every 250ms.
- Anchor to the bottom-right screen corner.
- Hide from taskbar/window switcher where possible.
- Implement click-through as a core feature.
- Add a temporary dummy data source, then read samples from collector IPC.

Deliverables:

- A running overlay using dummy values.
- A running overlay using real samples from the collector.
- Verified click-through on the current desktop session.
- Clear notes for any Wayland/X11 compositor limitation.

### Agent 3: Collector and eBPF

Ownership:

- `crates/cfos-collector`
- `crates/cfos-ebpf`
- traffic backends
- aya loader
- Unix socket publishing

Responsibilities:

- Implement `/proc/net/dev` backend first.
- Implement interface selection or active-interface detection.
- Publish `RateSample` updates over `/run/user/$UID/cfos/speed.sock`.
- Create aya `tc` ingress and egress eBPF programs.
- Add RX/TX byte counters in BPF maps.
- Attach and detach eBPF programs cleanly.
- Keep `/proc/net/dev` as a fallback backend.

Deliverables:

- Collector runs unprivileged with `/proc/net/dev`.
- Collector publishes 250ms samples to the overlay.
- Collector runs with eBPF backend when started with required privileges.
- Clean detach behavior on exit.

## Agent Coordination Rules

- Agent 1 defines shared types first.
- Agent 2 and Agent 3 depend on `cfos-core`; neither should duplicate formatting or rate logic.
- Agent 2 can use dummy data until Agent 3 publishes real samples.
- Agent 3 can log samples to stdout until Agent 2 consumes socket data.
- IPC schema changes must be made in `cfos-core` before either side adopts them.
- Keep `/proc/net/dev` working until the eBPF backend is proven.

Suggested order:

1. Agent 1 creates workspace, core types, formatting, rate calculation, and config defaults.
2. Agent 2 builds the visual overlay against dummy `RateSample` values.
3. Agent 3 builds `/proc/net/dev` collection and socket publishing.
4. Agent 2 connects overlay to the collector socket.
5. Agent 3 adds aya/eBPF backend behind the same collector interface.
6. All agents verify the end-to-end flow against the same acceptance criteria.

## Minimal Configuration

Initial config file could support:

```toml
position = "bottom-right"
update_interval_ms = 250
click_through = true
opacity = 0.72
font_size = 12
units = "bytes"
interface = "auto"
```

## Open Questions

- Target display server: Wayland, X11, or both?
- Target compositor/desktop environment.
- Should VPN, bridge, docker, and virtual interfaces be included or ignored by default?
- Should traffic be shown for one active interface or summed across selected physical interfaces?
- Should there be a tray icon, CLI toggle, or hotkey for disabling click-through?

## First Implementation Milestone

Deliver a native overlay that:

- Runs unprivileged.
- Reads real traffic from `/proc/net/dev`.
- Updates every 0.25 seconds.
- Shows download and upload in the bottom-right corner.
- Uses `KB/s` and `MB/s` formatting.
- Supports click-through on at least X11 or the current target compositor.

After that works reliably, add the eBPF collector.
