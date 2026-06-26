use anyhow::{anyhow, bail, Context, Result};
use aya::maps::Array;
use aya::programs::{tc, SchedClassifier, TcAttachType};
use aya::Ebpf;
use cfos_core::{CollectorSource, RateCalculator, TrafficCounters};
use std::convert::TryInto;
use std::env;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_INTERVAL: Duration = Duration::from_millis(250);
const PROC_NET_DEV: &str = "/proc/net/dev";
const PROC_NET_ROUTE: &str = "/proc/net/route";
const SYS_CLASS_NET: &str = "/sys/class/net";

fn main() -> Result<()> {
    let args = Args::parse(env::args().skip(1))?;
    let mut backend = args.backend.build(args.iface, args.ebpf)?;
    let broadcaster = SocketBroadcaster::bind(args.socket_path.unwrap_or(default_socket_path()?))?;
    let mut calculator = RateCalculator::default();

    eprintln!(
        "cfos-collector publishing samples on {}",
        broadcaster.path().display()
    );

    loop {
        let counters = backend.read_counters()?;
        let now = Instant::now();

        if let Some(sample) = calculator.sample(counters, now) {
            broadcaster.publish(&serde_json::to_vec(&sample)?)?;
        }

        thread::sleep(DEFAULT_INTERVAL);
    }
}

#[derive(Debug)]
struct Args {
    backend: BackendMode,
    iface: Option<String>,
    socket_path: Option<PathBuf>,
    ebpf: EbpfOptions,
}

#[derive(Debug)]
struct EbpfOptions {
    object_path: Option<PathBuf>,
    ingress_program: String,
    egress_program: String,
}

impl Default for EbpfOptions {
    fn default() -> Self {
        Self {
            object_path: None,
            ingress_program: "count_ingress".to_string(),
            egress_program: "count_egress".to_string(),
        }
    }
}

impl Args {
    fn parse<I>(args: I) -> Result<Self>
    where
        I: IntoIterator<Item = String>,
    {
        let mut backend = BackendMode::ProcNetDev;
        let mut iface = None;
        let mut socket_path = None;
        let mut ebpf = EbpfOptions::default();
        let mut iter = args.into_iter();

        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--backend" => {
                    let value = iter.next().context("--backend requires a value")?;
                    backend = BackendMode::parse(&value)?;
                }
                "--iface" => {
                    iface = Some(iter.next().context("--iface requires an interface name")?);
                }
                "--socket" => {
                    socket_path = Some(PathBuf::from(
                        iter.next().context("--socket requires a path")?,
                    ));
                }
                "--ebpf-object" => {
                    ebpf.object_path = Some(PathBuf::from(
                        iter.next().context("--ebpf-object requires a path")?,
                    ));
                }
                "--ingress-program" => {
                    ebpf.ingress_program =
                        iter.next().context("--ingress-program requires a name")?;
                }
                "--egress-program" => {
                    ebpf.egress_program =
                        iter.next().context("--egress-program requires a name")?;
                }
                "--help" | "-h" => {
                    print_help();
                    std::process::exit(0);
                }
                other if other.starts_with("--backend=") => {
                    backend = BackendMode::parse(&other["--backend=".len()..])?;
                }
                other if other.starts_with("--iface=") => {
                    iface = Some(other["--iface=".len()..].to_string());
                }
                other if other.starts_with("--socket=") => {
                    socket_path = Some(PathBuf::from(&other["--socket=".len()..]));
                }
                other if other.starts_with("--ebpf-object=") => {
                    ebpf.object_path = Some(PathBuf::from(&other["--ebpf-object=".len()..]));
                }
                other if other.starts_with("--ingress-program=") => {
                    ebpf.ingress_program = other["--ingress-program=".len()..].to_string();
                }
                other if other.starts_with("--egress-program=") => {
                    ebpf.egress_program = other["--egress-program=".len()..].to_string();
                }
                other => bail!("unknown argument `{other}`"),
            }
        }

        Ok(Self {
            backend,
            iface,
            socket_path,
            ebpf,
        })
    }
}

fn print_help() {
    println!(
        "Usage: cfos-collector [--backend proc|ebpf] [--iface IFACE] [--socket PATH]\n\
         \n\
         eBPF options:\n\
           --ebpf-object PATH       compiled aya eBPF object file\n\
           --ingress-program NAME   ingress classifier name, default count_ingress\n\
           --egress-program NAME    egress classifier name, default count_egress\n\
         \n\
         Defaults to the /proc/net/dev backend, auto-selects the default non-loopback interface,\n\
         and publishes newline-delimited JSON RateSample messages every 250ms."
    );
}

#[derive(Debug, Clone, Copy)]
enum BackendMode {
    ProcNetDev,
    Ebpf,
}

impl BackendMode {
    fn parse(input: &str) -> Result<Self> {
        match input {
            "proc" | "proc-net-dev" => Ok(Self::ProcNetDev),
            "ebpf" | "aya" => Ok(Self::Ebpf),
            other => bail!("unsupported backend `{other}`; expected `proc` or `ebpf`"),
        }
    }

    fn build(self, iface: Option<String>, ebpf: EbpfOptions) -> Result<Box<dyn CounterBackend>> {
        match self {
            Self::ProcNetDev => Ok(Box::new(ProcNetDevBackend::new(iface))),
            Self::Ebpf => Ok(Box::new(EbpfBackend::load(iface, ebpf)?)),
        }
    }
}

trait CounterBackend {
    fn read_counters(&mut self) -> Result<TrafficCounters>;
}

#[derive(Debug)]
struct ProcNetDevBackend {
    requested_iface: Option<String>,
    selected_iface: Option<String>,
}

impl ProcNetDevBackend {
    fn new(requested_iface: Option<String>) -> Self {
        Self {
            requested_iface,
            selected_iface: None,
        }
    }

    fn select_interface(&self, devices: &[DeviceCounters]) -> Result<String> {
        if let Some(iface) = &self.requested_iface {
            if devices.iter().any(|device| device.interface == *iface) {
                return Ok(iface.clone());
            }

            bail!("interface `{iface}` was not found in {PROC_NET_DEV}");
        }

        if let Some(iface) = first_active_ethernet_interface(devices) {
            return Ok(iface);
        }

        if let Ok(default_iface) = default_route_interface() {
            if default_iface != "lo"
                && devices
                    .iter()
                    .any(|device| device.interface == default_iface)
            {
                return Ok(default_iface);
            }
        }

        devices
            .iter()
            .filter(|device| device.interface != "lo")
            .max_by_key(|device| device.rx_bytes.saturating_add(device.tx_bytes))
            .map(|device| device.interface.clone())
            .ok_or_else(|| anyhow!("no non-loopback interfaces found in {PROC_NET_DEV}"))
    }
}

impl CounterBackend for ProcNetDevBackend {
    fn read_counters(&mut self) -> Result<TrafficCounters> {
        let input =
            fs::read_to_string(PROC_NET_DEV).with_context(|| format!("read {PROC_NET_DEV}"))?;
        let devices = parse_proc_net_dev(&input)?;

        if self.selected_iface.is_none() {
            self.selected_iface = Some(self.select_interface(&devices)?);
        }

        let iface = self
            .selected_iface
            .as_ref()
            .expect("selected interface should be set");
        let device = devices
            .iter()
            .find(|device| device.interface == *iface)
            .with_context(|| {
                format!("selected interface `{iface}` disappeared from {PROC_NET_DEV}")
            })?;

        Ok(TrafficCounters {
            rx_bytes: device.rx_bytes,
            tx_bytes: device.tx_bytes,
            interface: device.interface.clone(),
            source: CollectorSource::ProcNetDev,
        })
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct EbpfTrafficCounters {
    rx_bytes: u64,
    tx_bytes: u64,
}

unsafe impl aya::Pod for EbpfTrafficCounters {}

#[derive(Debug)]
struct EbpfBackend {
    _bpf: Ebpf,
    interface: String,
}

impl EbpfBackend {
    fn load(requested_iface: Option<String>, options: EbpfOptions) -> Result<Self> {
        let interface = select_startup_interface(requested_iface)?;
        let object_path = resolve_ebpf_object_path(options.object_path)?;

        if !object_path.exists() {
            bail!(
                "eBPF object {} does not exist; build crates/cfos-ebpf first or pass --ebpf-object PATH",
                object_path.display()
            );
        }

        let mut bpf = Ebpf::load_file(&object_path)
            .with_context(|| format!("load eBPF object {}", object_path.display()))?;

        match tc::qdisc_add_clsact(&interface) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("add clsact qdisc to interface `{interface}`"));
            }
        }

        attach_classifier(
            &mut bpf,
            &options.ingress_program,
            &interface,
            TcAttachType::Ingress,
        )?;
        attach_classifier(
            &mut bpf,
            &options.egress_program,
            &interface,
            TcAttachType::Egress,
        )?;

        // Validate that the map exists and has the layout the userspace backend
        // expects before entering the publish loop.
        let stats: Array<_, EbpfTrafficCounters> = Array::try_from(
            bpf.map("STATS")
                .context("eBPF object is missing required STATS array map")?,
        )?;
        let _ = stats.get(&0, 0).context("read initial STATS[0]")?;

        eprintln!(
            "cfos-collector attached eBPF classifiers to {interface} from {}",
            object_path.display()
        );

        Ok(Self {
            _bpf: bpf,
            interface,
        })
    }
}

impl CounterBackend for EbpfBackend {
    fn read_counters(&mut self) -> Result<TrafficCounters> {
        let stats: Array<_, EbpfTrafficCounters> = Array::try_from(
            self._bpf
                .map("STATS")
                .context("eBPF object is missing required STATS array map")?,
        )?;
        let counters = stats.get(&0, 0).context("read eBPF STATS[0]")?;

        Ok(TrafficCounters {
            rx_bytes: counters.rx_bytes,
            tx_bytes: counters.tx_bytes,
            interface: self.interface.clone(),
            source: CollectorSource::Ebpf,
        })
    }
}

fn attach_classifier(
    bpf: &mut Ebpf,
    program_name: &str,
    interface: &str,
    attach_type: TcAttachType,
) -> Result<()> {
    let program: &mut SchedClassifier = bpf
        .program_mut(program_name)
        .with_context(|| format!("eBPF object is missing program `{program_name}`"))?
        .try_into()
        .with_context(|| format!("program `{program_name}` is not a tc classifier"))?;

    program
        .load()
        .with_context(|| format!("load tc classifier `{program_name}`"))?;
    program
        .attach(interface, attach_type)
        .with_context(|| format!("attach `{program_name}` to `{interface}` as {attach_type:?}"))?;

    Ok(())
}

fn select_startup_interface(requested_iface: Option<String>) -> Result<String> {
    let input = fs::read_to_string(PROC_NET_DEV).with_context(|| format!("read {PROC_NET_DEV}"))?;
    let devices = parse_proc_net_dev(&input)?;
    ProcNetDevBackend::new(requested_iface).select_interface(&devices)
}

fn resolve_ebpf_object_path(cli_path: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = cli_path {
        return Ok(path);
    }

    if let Ok(path) = env::var("CFOS_EBPF_OBJECT") {
        return Ok(PathBuf::from(path));
    }

    Ok(PathBuf::from(
        "target/bpfel-unknown-none/release/libcfos_ebpf.so",
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DeviceCounters {
    interface: String,
    rx_bytes: u64,
    tx_bytes: u64,
}

fn parse_proc_net_dev(input: &str) -> Result<Vec<DeviceCounters>> {
    let mut devices = Vec::new();

    for line in input.lines().skip(2) {
        let Some((iface, counters)) = line.split_once(':') else {
            continue;
        };
        let fields = counters.split_whitespace().collect::<Vec<_>>();
        if fields.len() < 16 {
            bail!(
                "malformed {PROC_NET_DEV} line for interface `{}`",
                iface.trim()
            );
        }

        devices.push(DeviceCounters {
            interface: iface.trim().to_string(),
            rx_bytes: fields[0]
                .parse()
                .with_context(|| format!("parse rx bytes for `{}`", iface.trim()))?,
            tx_bytes: fields[8]
                .parse()
                .with_context(|| format!("parse tx bytes for `{}`", iface.trim()))?,
        });
    }

    if devices.is_empty() {
        bail!("no interfaces found in {PROC_NET_DEV}");
    }

    Ok(devices)
}

fn default_route_interface() -> Result<String> {
    let input =
        fs::read_to_string(PROC_NET_ROUTE).with_context(|| format!("read {PROC_NET_ROUTE}"))?;

    for line in input.lines().skip(1) {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.len() >= 2 && fields[1] == "00000000" {
            return Ok(fields[0].to_string());
        }
    }

    bail!("no default route in {PROC_NET_ROUTE}");
}

fn first_active_ethernet_interface(devices: &[DeviceCounters]) -> Option<String> {
    let mut names = devices
        .iter()
        .map(|device| device.interface.as_str())
        .filter(|name| is_active_physical_ethernet(name))
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.first().map(|name| (*name).to_string())
}

fn is_active_physical_ethernet(name: &str) -> bool {
    if name == "lo" {
        return false;
    }

    let path = Path::new(SYS_CLASS_NET).join(name);
    let Ok(interface_type) = fs::read_to_string(path.join("type")) else {
        return false;
    };
    if interface_type.trim() != "1" {
        return false;
    }

    let Ok(operstate) = fs::read_to_string(path.join("operstate")) else {
        return false;
    };
    if operstate.trim() != "up" {
        return false;
    }

    path.join("device").exists() && !path.join("wireless").exists()
}

#[derive(Debug)]
struct SocketBroadcaster {
    path: PathBuf,
    clients: Arc<Mutex<Vec<UnixStream>>>,
}

impl SocketBroadcaster {
    fn bind(path: PathBuf) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create socket directory {}", parent.display()))?;
        }

        remove_stale_socket(&path)?;

        let listener = UnixListener::bind(&path)
            .with_context(|| format!("bind unix socket {}", path.display()))?;
        let clients = Arc::new(Mutex::new(Vec::new()));
        let accept_clients = Arc::clone(&clients);

        thread::spawn(move || {
            for incoming in listener.incoming() {
                match incoming {
                    Ok(stream) => {
                        let _ = stream.set_nonblocking(true);
                        if let Ok(mut clients) = accept_clients.lock() {
                            clients.push(stream);
                        }
                    }
                    Err(error) => {
                        eprintln!("cfos-collector socket accept error: {error}");
                        thread::sleep(Duration::from_millis(250));
                    }
                }
            }
        });

        Ok(Self { path, clients })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn publish(&self, payload: &[u8]) -> Result<()> {
        let mut clients = self
            .clients
            .lock()
            .map_err(|_| anyhow!("socket client list lock was poisoned"))?;

        let mut framed = Vec::with_capacity(payload.len() + 1);
        framed.extend_from_slice(payload);
        framed.push(b'\n');

        clients.retain_mut(|stream| match stream.write_all(&framed) {
            Ok(()) => true,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::BrokenPipe | ErrorKind::ConnectionReset
                ) =>
            {
                false
            }
            Err(error) => {
                eprintln!("cfos-collector client write error: {error}");
                false
            }
        });

        Ok(())
    }
}

fn remove_stale_socket(path: &Path) -> Result<()> {
    match UnixStream::connect(path) {
        Ok(mut stream) => {
            let _ = stream.write_all(b"\n");
            bail!("socket {} is already in use", path.display());
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => {
            fs::remove_file(path)
                .with_context(|| format!("remove stale socket {}", path.display()))?;
            Ok(())
        }
    }
}

fn default_socket_path() -> Result<PathBuf> {
    let uid = env::var("UID").or_else(|_| current_uid_from_proc())?;
    Ok(PathBuf::from(format!("/run/user/{uid}/cfos/speed.sock")))
}

fn current_uid_from_proc() -> std::result::Result<String, env::VarError> {
    let mut input = String::new();
    fs::File::open("/proc/self/status")
        .and_then(|mut file| file.read_to_string(&mut input))
        .map_err(|_| env::VarError::NotPresent)?;

    for line in input.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            if let Some(uid) = rest.split_whitespace().next() {
                return Ok(uid.to_string());
            }
        }
    }

    Err(env::VarError::NotPresent)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROC_NET_DEV_SAMPLE: &str = "\
Inter-|   Receive                                                |  Transmit\n\
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n\
    lo: 10 0 0 0 0 0 0 0 20 0 0 0 0 0 0 0\n\
  eth0: 1234 1 0 0 0 0 0 0 5678 2 0 0 0 0 0 0\n";

    #[test]
    fn parses_rx_and_tx_bytes_from_proc_net_dev() {
        let devices = parse_proc_net_dev(PROC_NET_DEV_SAMPLE).expect("sample should parse");

        assert_eq!(
            devices,
            vec![
                DeviceCounters {
                    interface: "lo".to_string(),
                    rx_bytes: 10,
                    tx_bytes: 20,
                },
                DeviceCounters {
                    interface: "eth0".to_string(),
                    rx_bytes: 1234,
                    tx_bytes: 5678,
                },
            ]
        );
    }

    #[test]
    fn selected_named_interface_must_exist() {
        let backend = ProcNetDevBackend::new(Some("wlan0".to_string()));
        let devices = parse_proc_net_dev(PROC_NET_DEV_SAMPLE).expect("sample should parse");

        assert!(backend.select_interface(&devices).is_err());
    }

    #[test]
    fn backend_argument_accepts_ebpf_placeholder_mode() {
        let args = Args::parse(["--backend", "ebpf"].into_iter().map(str::to_string))
            .expect("backend arg should parse");

        assert!(matches!(args.backend, BackendMode::Ebpf));
    }

    #[test]
    fn first_active_ethernet_is_optional() {
        let devices = parse_proc_net_dev(PROC_NET_DEV_SAMPLE).expect("sample should parse");
        let selected = first_active_ethernet_interface(&devices);

        assert!(selected.is_none() || selected.as_deref() == Some("eth0"));
    }
}
