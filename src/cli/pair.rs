//! `h0x pair`: shows a one-time link and QR code that adds this machine to the
//! HyperOx phone app. The phone panel is `h0x-core bridge web`, kept alive by
//! h0x-core as the background terminal `h0x-bridge-web`, the same way the
//! desktop app starts it.

use std::io::{BufRead, IsTerminal as _, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

const HELP: &str = "Usage:
  h0x pair [--lan | --tailscale | --tunnel]
  h0x --pair [--lan | --tailscale | --tunnel]

Shows a link and QR code that adds this machine to the Hyper-0x ADE phone app.
Without a flag, asks how the phone reaches this machine:
  --lan        phone on the same Wi-Fi
  --tailscale  phone on your Tailscale network
  --tunnel     anywhere, through a Cloudflare tunnel
The link works once and expires in 5 minutes. Needs h0x-core (H0X_CORE_BIN, its
install folder, or PATH).";

const TERMINAL: &str = "h0x-bridge-web";
const LABEL: &str = "h0x-bridge=web";
const INSTALL_HINT: &str = "h0x-core was not found. Install it (https://github.com/hyper-0x/h0x-ADE-Core-Releases/releases) or set H0X_CORE_BIN to its path.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Lan,
    Tailscale,
    Tunnel,
    /// Only ever read from a running panel, never requested.
    Local,
    Vps,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Lan => "same Wi-Fi",
            Mode::Tailscale => "Tailscale",
            Mode::Tunnel => "Cloudflare tunnel",
            Mode::Local => "this machine only",
            Mode::Vps => "your VPS",
        }
    }

    fn core_args(self) -> &'static [&'static str] {
        match self {
            Mode::Lan => &["--lan"],
            Mode::Tailscale => &["--tailscale"],
            Mode::Tunnel => &["--tunnel", "--yes"],
            Mode::Local | Mode::Vps => &[],
        }
    }
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

trait Core {
    fn run(&self, args: &[String]) -> std::io::Result<Out>;
}

struct RealCore(PathBuf);

impl Core for RealCore {
    fn run(&self, args: &[String]) -> std::io::Result<Out> {
        let out = std::process::Command::new(&self.0)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()?;
        Ok(Out {
            code: out.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

pub(super) fn run_pair_command(args: &[String]) -> std::io::Result<i32> {
    let mode = match parse_args(args) {
        Ok(Parsed::Help) => {
            println!("{HELP}");
            return Ok(0);
        }
        Ok(Parsed::Mode(mode)) => mode,
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!("{HELP}");
            return Ok(2);
        }
    };
    let mode = match mode {
        Some(mode) => mode,
        None if std::io::stdin().is_terminal() => {
            match pick(&mut std::io::stdin().lock(), &mut std::io::stderr()) {
                Some(mode) => mode,
                None => {
                    eprintln!("error: pick 1, 2 or 3");
                    return Ok(2);
                }
            }
        }
        None => {
            eprintln!("error: say how the phone connects: --lan, --tailscale or --tunnel");
            return Ok(2);
        }
    };
    let Some(bin) = find_core(&CoreSearch::from_env()) else {
        eprintln!("error: {INSTALL_HINT}");
        return Ok(1);
    };
    let core_path = bin.to_string_lossy().into_owned();
    let core = RealCore(bin);
    let wait = Wait {
        poll: Duration::from_secs(1),
        limit: Duration::from_secs(60),
    };
    Ok(pair(&core, &core_path, mode, &wait, &mut std::io::stdout()))
}

enum Parsed {
    Help,
    Mode(Option<Mode>),
}

fn parse_args(args: &[String]) -> Result<Parsed, String> {
    let mut mode = None;
    for arg in args {
        let next = match arg.as_str() {
            "--help" | "-h" | "help" => return Ok(Parsed::Help),
            "--lan" => Mode::Lan,
            "--tailscale" => Mode::Tailscale,
            "--tunnel" => Mode::Tunnel,
            other => return Err(format!("unknown option: {other}")),
        };
        if mode.replace(next).is_some() {
            return Err("choose only one of --lan, --tailscale, --tunnel".into());
        }
    }
    Ok(Parsed::Mode(mode))
}

fn parse_choice(line: &str) -> Option<Mode> {
    match line.trim() {
        "1" => Some(Mode::Lan),
        "2" => Some(Mode::Tailscale),
        "3" => Some(Mode::Tunnel),
        _ => None,
    }
}

fn pick(input: &mut impl BufRead, prompt: &mut impl Write) -> Option<Mode> {
    let _ = write!(
        prompt,
        "How does your phone reach this machine?\n  1) Same Wi-Fi\n  2) Tailscale\n  3) Cloudflare tunnel (anywhere)\nChoose [1-3]: "
    );
    let _ = prompt.flush();
    let mut line = String::new();
    input.read_line(&mut line).ok()?;
    parse_choice(&line)
}

/// Where to look for h0x-core, in order: `H0X_CORE_BIN`, the install folders,
/// then PATH.
struct CoreSearch {
    env_bin: Option<PathBuf>,
    install_dirs: Vec<PathBuf>,
    path: Option<std::ffi::OsString>,
}

impl CoreSearch {
    fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_default();
        let mut install_dirs: Vec<PathBuf> = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .into_iter()
            .collect();
        install_dirs.extend(if cfg!(windows) {
            let local = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData/Local"));
            vec![local.join("Programs/h0x-core"), home.join(".cargo/bin")]
        } else {
            vec![
                home.join(".local/bin"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
                home.join(".cargo/bin"),
            ]
        });
        Self {
            env_bin: std::env::var_os("H0X_CORE_BIN")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            install_dirs,
            path: std::env::var_os("PATH"),
        }
    }
}

fn find_core(search: &CoreSearch) -> Option<PathBuf> {
    // An explicit H0X_CORE_BIN is never silently replaced by another core.
    if let Some(bin) = &search.env_bin {
        return bin.is_file().then(|| bin.clone());
    }
    let name = format!("h0x-core{}", std::env::consts::EXE_SUFFIX);
    let path_dirs = search
        .path
        .iter()
        .flat_map(std::env::split_paths)
        .collect::<Vec<_>>();
    // Absolute folders only: a relative or empty PATH entry means "here".
    search
        .install_dirs
        .iter()
        .chain(path_dirs.iter())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
}

struct Wait {
    poll: Duration,
    limit: Duration,
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_string()).collect()
}

fn core_error(what: &str, out: &Out) -> String {
    let text = if out.stderr.trim().is_empty() {
        out.stdout.trim()
    } else {
        out.stderr.trim()
    };
    format!("{what}: {text}")
}

/// The panel's one JSON line (`url`/`pair`), if it has printed it yet.
fn panel_info(text: &str) -> Option<Value> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .find(|v| v.get("url").is_some() || v.get("pair").is_some())
}

/// Which way the running panel is reachable: its `mode` field, or (older
/// core) a guess from what it printed.
fn panel_mode(info: &Value) -> Mode {
    match info["mode"].as_str() {
        Some("lan") => return Mode::Lan,
        Some("tailscale") => return Mode::Tailscale,
        Some("tunnel") => return Mode::Tunnel,
        Some("vps") => return Mode::Vps,
        Some("local") => return Mode::Local,
        _ => {}
    }
    if info["tunnel"].is_string() {
        return Mode::Tunnel;
    }
    let host_of = |key: &str| {
        let url = info[key].as_str().unwrap_or("");
        url.split_once("://")
            .map_or(url, |(_, rest)| rest)
            .split(['/', ':'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let (url_host, pair_host) = (host_of("url"), host_of("pair"));
    let on = |suffix: &str| url_host.ends_with(suffix) || pair_host.ends_with(suffix);
    if on(".trycloudflare.com") {
        return Mode::Tunnel;
    }
    let cgnat = url_host
        .strip_prefix("100.")
        .and_then(|rest| rest.split('.').next())
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (64..128).contains(&n));
    if cgnat || on(".ts.net") {
        Mode::Tailscale
    } else {
        Mode::Lan
    }
}

fn panel_running(core: &impl Core) -> Result<bool, String> {
    let out = core
        .run(&strings(&["ls", "--json"]))
        .map_err(|e| format!("could not run h0x-core: {e}"))?;
    if out.code != 0 {
        return Err(core_error("h0x-core ls failed", &out));
    }
    let json: Value = serde_json::from_str(out.stdout.trim())
        .map_err(|_| "could not read h0x-core's terminal list".to_string())?;
    Ok(json["terminals"].as_array().is_some_and(|terminals| {
        terminals
            .iter()
            .any(|t| t["name"] == TERMINAL && t["state"] != "finished")
    }))
}

fn read_panel(core: &impl Core) -> Result<Option<Value>, String> {
    let out = core
        .run(&strings(&["read", TERMINAL]))
        .map_err(|e| format!("could not run h0x-core: {e}"))?;
    Ok(panel_info(&out.stdout))
}

fn wait_for_panel(core: &impl Core, wait: &Wait) -> Result<Value, String> {
    let start = Instant::now();
    loop {
        if let Some(info) = read_panel(core)? {
            return Ok(info);
        }
        if !panel_running(core)? {
            return Err("the phone panel stopped while starting; run `h0x-core read h0x-bridge-web` to see why".into());
        }
        if start.elapsed() >= wait.limit {
            return Err("the phone panel did not become ready within 60 seconds".into());
        }
        std::thread::sleep(wait.poll);
    }
}

fn ensure_panel(core: &impl Core, core_path: &str, mode: Mode, wait: &Wait) -> Result<(), String> {
    if panel_running(core)? {
        let info = wait_for_panel(core, wait)?;
        let running = panel_mode(&info);
        if running != mode {
            return Err(format!(
                "the phone panel is already running for {}, not {}. Stop it first with `h0x-core kill {TERMINAL}`, then run this again.",
                running.name(),
                mode.name()
            ));
        }
        return Ok(());
    }
    let mut args = strings(&[
        "run",
        "--bg",
        "--keep",
        "--no-parent",
        "--outlive-parent",
        "--name",
        TERMINAL,
        "--label",
        LABEL,
        "--",
        core_path,
        "bridge",
        "web",
        "--json",
    ]);
    args.extend(strings(mode.core_args()));
    let out = core
        .run(&args)
        .map_err(|e| format!("could not run h0x-core: {e}"))?;
    if out.code != 0 {
        return Err(core_error("could not start the phone panel", &out));
    }
    wait_for_panel(core, wait)?;
    Ok(())
}

fn pair(
    core: &impl Core,
    core_path: &str,
    mode: Mode,
    wait: &Wait,
    stdout: &mut impl Write,
) -> i32 {
    if let Err(message) = ensure_panel(core, core_path, mode, wait) {
        eprintln!("error: {message}");
        return 1;
    }
    let out = match core.run(&strings(&[
        "bridge",
        "pair",
        "--transport",
        "web",
        "--link",
    ])) {
        Ok(out) => out,
        Err(e) => {
            eprintln!("error: could not run h0x-core: {e}");
            return 1;
        }
    };
    if out.code != 0 {
        eprintln!(
            "error: {}",
            core_error("could not make a pairing link", &out)
        );
        return 1;
    }
    let _ = write!(stdout, "{}", out.stdout);
    if !out.stdout.ends_with('\n') {
        let _ = writeln!(stdout);
    }
    let _ = writeln!(
        stdout,
        "On your phone: Hyper-0x ADE -> Add machine -> Scan QR"
    );
    0
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    struct Fake {
        calls: RefCell<Vec<Vec<String>>>,
        running: RefCell<bool>,
        panel_line: &'static str,
        empty_reads: RefCell<u32>,
    }

    impl Fake {
        fn new(running: bool, panel_line: &'static str) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                running: RefCell::new(running),
                panel_line,
                empty_reads: RefCell::new(0),
            }
        }

        fn called(&self, first: &str) -> bool {
            self.calls.borrow().iter().any(|c| c[0] == first)
        }
    }

    impl Core for Fake {
        fn run(&self, args: &[String]) -> std::io::Result<Out> {
            self.calls.borrow_mut().push(args.to_vec());
            let ok = |stdout: &str| {
                Ok(Out {
                    code: 0,
                    stdout: stdout.into(),
                    stderr: String::new(),
                })
            };
            match args[0].as_str() {
                "ls" => {
                    let state = if *self.running.borrow() {
                        "live"
                    } else {
                        "finished"
                    };
                    ok(&format!(
                        r#"{{"terminals":[{{"name":"h0x-bridge-web","state":"{state}"}}]}}"#
                    ))
                }
                "run" => {
                    *self.running.borrow_mut() = true;
                    ok("{}")
                }
                "read" => {
                    let mut empty = self.empty_reads.borrow_mut();
                    if *empty > 0 {
                        *empty -= 1;
                        return ok("starting\n");
                    }
                    ok(self.panel_line)
                }
                "bridge" => ok("https://link\n[qr]\nexpires in 5 minutes\n"),
                _ => ok(""),
            }
        }
    }

    const LAN: &str = r#"{"url":"http://192.168.1.5:8377/","pair":"http://192.168.1.5:8377/#pair=x","tunnel":null}"#;
    const TS: &str = r#"{"url":"http://100.101.1.2:8377/","pair":"https://pc.tail.ts.net:8377/#pair=x","tunnel":null}"#;
    const TUNNEL: &str = r#"{"url":"http://192.168.1.5:8377/","pair":"https://a.trycloudflare.com/#pair=x","tunnel":"https://a.trycloudflare.com"}"#;

    fn quick() -> Wait {
        Wait {
            poll: Duration::ZERO,
            limit: Duration::from_secs(5),
        }
    }

    fn s(items: &[&str]) -> Vec<String> {
        strings(items)
    }

    #[test]
    fn mode_flags_parse() {
        let mode = |a: &[&str]| match parse_args(&s(a)) {
            Ok(Parsed::Mode(m)) => Ok(m),
            Ok(Parsed::Help) => Err("help".to_string()),
            Err(e) => Err(e),
        };
        assert_eq!(mode(&[]), Ok(None));
        assert_eq!(mode(&["--lan"]), Ok(Some(Mode::Lan)));
        assert_eq!(mode(&["--tailscale"]), Ok(Some(Mode::Tailscale)));
        assert_eq!(mode(&["--tunnel"]), Ok(Some(Mode::Tunnel)));
        assert!(mode(&["--lan", "--tunnel"]).is_err());
        assert!(mode(&["--bogus"]).is_err());
        assert!(matches!(parse_args(&s(&["--help"])), Ok(Parsed::Help)));
    }

    #[test]
    fn mode_flags_become_core_args() {
        assert_eq!(Mode::Lan.core_args(), ["--lan"]);
        assert_eq!(Mode::Tailscale.core_args(), ["--tailscale"]);
        assert_eq!(Mode::Tunnel.core_args(), ["--tunnel", "--yes"]);
    }

    #[test]
    fn picker_parses_numbers() {
        assert_eq!(parse_choice("1\n"), Some(Mode::Lan));
        assert_eq!(parse_choice(" 2 "), Some(Mode::Tailscale));
        assert_eq!(parse_choice("3"), Some(Mode::Tunnel));
        assert_eq!(parse_choice(""), None);
        assert_eq!(parse_choice("4"), None);
        assert_eq!(parse_choice("lan"), None);
        let mut out = Vec::new();
        assert_eq!(pick(&mut "3\n".as_bytes(), &mut out), Some(Mode::Tunnel));
        assert_eq!(pick(&mut "".as_bytes(), &mut out), None);
        assert!(String::from_utf8(out).unwrap().contains("Same Wi-Fi"));
    }

    #[test]
    fn core_lookup_order() {
        let tmp = std::env::temp_dir().join(format!("h0x-pair-{}", std::process::id()));
        let name = format!("h0x-core{}", std::env::consts::EXE_SUFFIX);
        let (a, b, c) = (tmp.join("env"), tmp.join("install"), tmp.join("path"));
        for d in [&a, &b, &c] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join(&name), "").unwrap();
        }
        let search = |env: Option<PathBuf>, install: &Path, path: &Path| CoreSearch {
            env_bin: env,
            install_dirs: vec![install.to_path_buf()],
            path: Some(std::env::join_paths([path]).unwrap()),
        };
        assert_eq!(
            find_core(&search(Some(a.join(&name)), &b, &c)),
            Some(a.join(&name))
        );
        assert_eq!(find_core(&search(None, &b, &c)), Some(b.join(&name)));
        assert_eq!(
            find_core(&search(None, &tmp.join("none"), &c)),
            Some(c.join(&name))
        );
        // A bad H0X_CORE_BIN is not replaced by another core.
        assert_eq!(find_core(&search(Some(tmp.join("gone")), &b, &c)), None);
        assert_eq!(
            find_core(&search(None, &tmp.join("none"), &tmp.join("none"))),
            None
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn panel_mode_from_output() {
        let m = |line: &str| panel_mode(&panel_info(line).unwrap());
        assert_eq!(m(LAN), Mode::Lan);
        assert_eq!(m(TS), Mode::Tailscale);
        assert_eq!(m(TUNNEL), Mode::Tunnel);
        assert!(panel_info("starting\n").is_none());
    }

    #[test]
    fn starts_panel_waits_and_prints_link() {
        let core = Fake::new(false, TUNNEL);
        *core.empty_reads.borrow_mut() = 2;
        let mut out = Vec::new();
        assert_eq!(pair(&core, "h0x-core", Mode::Tunnel, &quick(), &mut out), 0);
        let calls = core.calls.borrow();
        let run = calls.iter().find(|c| c[0] == "run").unwrap();
        assert_eq!(
            &run[1..],
            s(&[
                "--bg",
                "--keep",
                "--no-parent",
                "--outlive-parent",
                "--name",
                "h0x-bridge-web",
                "--label",
                "h0x-bridge=web",
                "--",
                "h0x-core",
                "bridge",
                "web",
                "--json",
                "--tunnel",
                "--yes"
            ])
        );
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("https://link"));
        assert!(text.contains("Hyper-0x ADE -> Add machine -> Scan QR"));
    }

    #[test]
    fn running_panel_in_same_mode_only_gets_a_link() {
        let core = Fake::new(true, TS);
        let mut out = Vec::new();
        assert_eq!(
            pair(&core, "h0x-core", Mode::Tailscale, &quick(), &mut out),
            0
        );
        assert!(!core.called("run"));
        assert!(core.called("bridge"));
    }

    #[test]
    fn running_panel_in_other_mode_is_refused() {
        let core = Fake::new(true, LAN);
        let mut out = Vec::new();
        assert_eq!(pair(&core, "h0x-core", Mode::Tunnel, &quick(), &mut out), 1);
        assert!(!core.called("run"));
        assert!(!core.called("bridge"));
        assert!(out.is_empty());
        let err = ensure_panel(&core, "h0x-core", Mode::Tunnel, &quick()).unwrap_err();
        assert!(err.contains("h0x-core kill h0x-bridge-web"), "{err}");
        assert!(err.contains("same Wi-Fi"), "{err}");
    }
}

/// Edge cases for EP-R1 written from the diff and AC only. Every core call goes
/// to a scripted fake; nothing here starts a real h0x-core or touches the network.
#[cfg(test)]
mod edge_tests {
    use std::cell::RefCell;
    use std::ffi::OsString;

    use super::*;

    type Reply = (i32, &'static str, &'static str);

    /// Scripted core: each command has a queue of replies; the last one repeats.
    struct Scripted {
        calls: RefCell<Vec<Vec<String>>>,
        ls: RefCell<Vec<Reply>>,
        read: RefCell<Vec<Reply>>,
        run: Reply,
        bridge: Reply,
        fail_io: Option<&'static str>,
    }

    const LIVE: Reply = (
        0,
        r#"{"terminals":[{"name":"h0x-bridge-web","state":"live"}]}"#,
        "",
    );
    const FINISHED: Reply = (
        0,
        r#"{"terminals":[{"name":"h0x-bridge-web","state":"finished"}]}"#,
        "",
    );
    const NONE: Reply = (0, r#"{"terminals":[]}"#, "");
    const NOT_READY: Reply = (0, "starting bridge...\n", "");
    const LINK: Reply = (
        0,
        "https://pc.example/#pair=CODE123\n[qr]\nexpires in 5 minutes\n",
        "",
    );

    const LAN: &str = r#"{"url":"http://192.168.1.5:8377/","pair":"http://192.168.1.5:8377/#pair=PANELSECRET","tunnel":null}"#;
    const TS: &str = r#"{"url":"http://100.101.1.2:8377/","pair":"https://pc.tail.ts.net:8377/#pair=PANELSECRET","tunnel":null}"#;
    const TUNNEL: &str = r#"{"url":"http://192.168.1.5:8377/","pair":"https://a.trycloudflare.com/#pair=PANELSECRET","tunnel":"https://a.trycloudflare.com"}"#;

    impl Scripted {
        fn new(ls: &[Reply], read: &[Reply]) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                ls: RefCell::new(ls.to_vec()),
                read: RefCell::new(read.to_vec()),
                run: (0, "{}", ""),
                bridge: LINK,
                fail_io: None,
            }
        }

        fn next(queue: &RefCell<Vec<Reply>>) -> Reply {
            let mut q = queue.borrow_mut();
            if q.len() > 1 {
                q.remove(0)
            } else {
                q[0]
            }
        }

        fn count(&self, first: &str) -> usize {
            self.calls.borrow().iter().filter(|c| c[0] == first).count()
        }

        fn run_args(&self) -> Vec<String> {
            self.calls
                .borrow()
                .iter()
                .find(|c| c[0] == "run")
                .cloned()
                .expect("core run was not called")
        }
    }

    impl Core for Scripted {
        fn run(&self, args: &[String]) -> std::io::Result<Out> {
            self.calls.borrow_mut().push(args.to_vec());
            if self.fail_io == Some(args[0].as_str()) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "fake: no such file",
                ));
            }
            let (code, stdout, stderr) = match args[0].as_str() {
                "ls" => Self::next(&self.ls),
                "read" => Self::next(&self.read),
                "run" => self.run,
                "bridge" => self.bridge,
                _ => (0, "", ""),
            };
            Ok(Out {
                code,
                stdout: stdout.into(),
                stderr: stderr.into(),
            })
        }
    }

    fn ready(line: &'static str) -> Reply {
        (0, line, "")
    }

    fn quick() -> Wait {
        Wait {
            poll: Duration::ZERO,
            limit: Duration::from_secs(5),
        }
    }

    fn run_pair(core: &Scripted, core_path: &str, mode: Mode) -> (i32, String) {
        let mut out = Vec::new();
        let code = pair(core, core_path, mode, &quick(), &mut out);
        (code, String::from_utf8(out).unwrap())
    }

    fn s(items: &[&str]) -> Vec<String> {
        strings(items)
    }

    fn dispatch(args: &[&str]) -> Option<i32> {
        match crate::cli::maybe_run(&s(args)).unwrap() {
            crate::cli::CommandOutcome::Handled(code) => Some(code),
            crate::cli::CommandOutcome::NotCli => None,
        }
    }

    fn mode_of(line: &str) -> Mode {
        panel_mode(&panel_info(line).expect("ready line not recognised"))
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("h0x pair edge {tag} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn core_name() -> String {
        format!("h0x-core{}", std::env::consts::EXE_SUFFIX)
    }

    fn put_core(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let bin = dir.join(core_name());
        std::fs::write(&bin, "").unwrap();
        bin
    }

    fn search(env: Option<PathBuf>, install: Vec<PathBuf>, path: Option<OsString>) -> CoreSearch {
        CoreSearch {
            env_bin: env,
            install_dirs: install,
            path,
        }
    }

    fn path_sep() -> &'static str {
        if cfg!(windows) {
            ";"
        } else {
            ":"
        }
    }

    // ---- AC1: flags, dispatch, picker -------------------------------------

    #[test]
    fn pair_dispatch_two_flags_exit_2_for_both_spellings() {
        for cmd in ["pair", "--pair"] {
            assert_eq!(
                dispatch(&["h0x", cmd, "--lan", "--tunnel"]),
                Some(2),
                "{cmd}"
            );
            assert_eq!(
                dispatch(&["h0x", cmd, "--tailscale", "--lan", "--tunnel"]),
                Some(2),
                "{cmd}"
            );
        }
    }

    #[test]
    fn pair_dispatch_unknown_flag_exit_2() {
        for cmd in ["pair", "--pair"] {
            for bad in ["--bogus", "--LAN", "lan", "-l", "--lan=1", ""] {
                assert_eq!(dispatch(&["h0x", cmd, bad]), Some(2), "{cmd} {bad:?}");
            }
            // An unknown flag next to a good one is still rejected.
            assert_eq!(
                dispatch(&["h0x", cmd, "--lan", "--bogus"]),
                Some(2),
                "{cmd}"
            );
        }
    }

    #[test]
    fn pair_same_flag_twice_is_more_than_one_flag() {
        assert!(parse_args(&s(&["--lan", "--lan"])).is_err());
        assert_eq!(run_pair_command(&s(&["--tunnel", "--tunnel"])).unwrap(), 2);
    }

    #[test]
    fn pair_help_exits_0_without_core() {
        for help in ["--help", "-h", "help"] {
            assert_eq!(run_pair_command(&s(&[help])).unwrap(), 0, "{help}");
        }
    }

    #[test]
    fn pair_no_flag_without_tty_asks_for_a_flag_exit_2() {
        if std::io::stdin().is_terminal() {
            // Only meaningful (and non-blocking) when stdin is not a TTY,
            // which is how nextest runs tests.
            return;
        }
        assert_eq!(run_pair_command(&[]).unwrap(), 2);
        assert_eq!(dispatch(&["h0x", "pair"]), Some(2));
        assert_eq!(dispatch(&["h0x", "--pair"]), Some(2));
    }

    #[test]
    fn pair_picker_prompt_lists_three_numbered_choices() {
        let mut prompt = Vec::new();
        let _ = pick(&mut "1\n".as_bytes(), &mut prompt);
        let text = String::from_utf8(prompt).unwrap();
        assert!(text.contains("1) Same Wi-Fi"), "{text}");
        assert!(text.contains("2) Tailscale"), "{text}");
        assert!(text.contains("3) Cloudflare tunnel"), "{text}");
        assert!(!text.contains("4)"), "{text}");
    }

    #[test]
    fn pair_picker_accepts_whitespace_and_crlf() {
        let p = |input: &str| pick(&mut input.as_bytes(), &mut Vec::new());
        assert_eq!(p("2\r\n"), Some(Mode::Tailscale));
        assert_eq!(p("  3\t\n"), Some(Mode::Tunnel));
        assert_eq!(p("\t1 \r\n"), Some(Mode::Lan));
        assert_eq!(p("1"), Some(Mode::Lan)); // EOF right after the digit
    }

    #[test]
    fn pair_picker_rejects_out_of_range_and_eof() {
        let p = |input: &[u8]| pick(&mut &input[..], &mut Vec::new());
        for bad in [
            &b"0\n"[..],
            b"4\n",
            b"-1\n",
            b"12\n",
            b"1 2\n",
            b"01\n",
            b"\n",
            b"   \r\n",
            b"",
            b"\xff\xfe\n",
        ] {
            assert_eq!(p(bad), None, "{:?}", String::from_utf8_lossy(bad));
        }
        // Only the first line counts.
        assert_eq!(p(b"\n1\n"), None);
    }

    // ---- AC2: core lookup -------------------------------------------------

    #[test]
    fn pair_env_core_bin_empty_string_is_treated_as_unset() {
        let saved = std::env::var_os("H0X_CORE_BIN");
        std::env::set_var("H0X_CORE_BIN", "");
        let found = CoreSearch::from_env().env_bin;
        match saved {
            Some(v) => std::env::set_var("H0X_CORE_BIN", v),
            None => std::env::remove_var("H0X_CORE_BIN"),
        }
        assert_eq!(found, None);
    }

    #[test]
    fn pair_from_env_search_order_exe_dir_then_install_dirs() {
        let search = CoreSearch::from_env();
        let exe_dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        assert_eq!(search.install_dirs.first(), Some(&exe_dir));
        let rest: Vec<String> = search.install_dirs[1..]
            .iter()
            .map(|d| d.to_string_lossy().replace('\\', "/"))
            .collect();
        if cfg!(windows) {
            assert_eq!(rest.len(), 2, "{rest:?}");
            assert!(rest[0].ends_with("Programs/h0x-core"), "{rest:?}");
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                assert!(
                    search.install_dirs[1].starts_with(PathBuf::from(local)),
                    "{rest:?}"
                );
            }
            assert!(rest[1].ends_with(".cargo/bin"), "{rest:?}");
        } else {
            assert_eq!(rest.len(), 4, "{rest:?}");
            assert!(rest[0].ends_with(".local/bin"), "{rest:?}");
            assert_eq!(rest[1], "/opt/homebrew/bin");
            assert_eq!(rest[2], "/usr/local/bin");
            assert!(rest[3].ends_with(".cargo/bin"), "{rest:?}");
        }
    }

    #[test]
    fn pair_env_core_bin_directory_is_an_error_without_fallback() {
        let tmp = scratch("envdir");
        let install = put_core(&tmp.join("install"));
        let install_dir = install.parent().unwrap().to_path_buf();
        let dir = tmp.join("a dir");
        std::fs::create_dir_all(&dir).unwrap();
        // Even a directory that is *named* like the core binary is rejected.
        let named = tmp.join(core_name());
        std::fs::create_dir_all(&named).unwrap();
        for bad in [dir, named, PathBuf::new()] {
            let found = find_core(&search(
                Some(bad.clone()),
                vec![install_dir.clone()],
                Some(OsString::from(&install_dir)),
            ));
            assert_eq!(found, None, "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pair_lookup_handles_paths_with_spaces() {
        let tmp = scratch("spaces");
        let bin = put_core(&tmp.join("Program Files").join("h0x core"));
        let dir = bin.parent().unwrap().to_path_buf();
        assert_eq!(
            find_core(&search(Some(bin.clone()), vec![], None)),
            Some(bin.clone())
        );
        assert_eq!(
            find_core(&search(None, vec![dir.clone()], None)),
            Some(bin.clone())
        );
        let path = std::env::join_paths([&dir]).unwrap();
        assert_eq!(find_core(&search(None, vec![], Some(path))), Some(bin));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(windows)]
    #[test]
    fn pair_lookup_accepts_verbatim_windows_paths() {
        let tmp = scratch("verbatim");
        let bin = put_core(&tmp.join("with space"));
        let verbatim = |p: &Path| PathBuf::from(format!(r"\\?\{}", p.display()));
        let env = verbatim(&bin);
        assert_eq!(
            find_core(&search(Some(env.clone()), vec![], None)),
            Some(env)
        );
        let dir = verbatim(bin.parent().unwrap());
        assert_eq!(
            find_core(&search(None, vec![dir.clone()], None)),
            Some(dir.join(core_name()))
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pair_lookup_ignores_relative_and_empty_path_entries() {
        let tmp = scratch("relpath");
        // A relative folder (from the test's cwd) that does contain a core.
        let rel = PathBuf::from(format!("h0x-pair-edge-rel-{}", std::process::id()));
        put_core(&rel);
        let abs = put_core(&tmp.join("abs"));
        let abs_dir = abs.parent().unwrap().display().to_string();
        let rel_dir = rel.display().to_string();
        let sep = path_sep();

        // Relative entries alone: never used.
        let only_rel = OsString::from(format!("{rel_dir}{sep}.{sep}{sep}"));
        let found_rel = find_core(&search(None, vec![], Some(only_rel)));
        // Relative install folders are skipped too.
        let found_rel_install = find_core(&search(None, vec![rel.clone()], None));
        // Empty and relative entries before an absolute one: the absolute one wins.
        let mixed = OsString::from(format!("{sep}{rel_dir}{sep}{sep}{abs_dir}{sep}"));
        let found_mixed = find_core(&search(None, vec![], Some(mixed)));
        let _ = std::fs::remove_dir_all(&rel);

        assert_eq!(found_rel, None);
        assert_eq!(found_rel_install, None);
        assert_eq!(found_mixed, Some(abs));
        // Empty PATH string and no PATH at all.
        assert_eq!(
            find_core(&search(None, vec![], Some(OsString::new()))),
            None
        );
        assert_eq!(find_core(&search(None, vec![], None)), None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pair_lookup_skips_a_directory_named_like_the_core() {
        let tmp = scratch("dirnamed");
        let fake_dir = tmp.join("first");
        std::fs::create_dir_all(fake_dir.join(core_name())).unwrap();
        let real = put_core(&tmp.join("second"));
        let path = std::env::join_paths([fake_dir.as_path(), real.parent().unwrap()]).unwrap();
        assert_eq!(find_core(&search(None, vec![], Some(path))), Some(real));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pair_install_dirs_win_over_path() {
        let tmp = scratch("order");
        let install = put_core(&tmp.join("install"));
        let on_path = put_core(&tmp.join("path"));
        let path = std::env::join_paths([on_path.parent().unwrap()]).unwrap();
        assert_eq!(
            find_core(&search(
                None,
                vec![tmp.join("missing"), install.parent().unwrap().to_path_buf()],
                Some(path)
            )),
            Some(install)
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pair_not_found_hint_says_how_to_install() {
        assert!(INSTALL_HINT.contains("H0X_CORE_BIN"));
        assert!(INSTALL_HINT.contains("https://github.com/hyper-0x/h0x-ADE-Core-Releases/releases"));
    }

    // ---- AC3: panel start / reuse / refuse ---------------------------------

    fn expected_run(core_path: &str, mode_args: &[&str]) -> Vec<String> {
        let mut v = s(&[
            "run",
            "--bg",
            "--keep",
            "--no-parent",
            "--outlive-parent",
            "--name",
            "h0x-bridge-web",
            "--label",
            "h0x-bridge=web",
            "--",
            core_path,
            "bridge",
            "web",
            "--json",
        ]);
        v.extend(s(mode_args));
        v
    }

    #[test]
    fn pair_core_path_with_spaces_is_one_argv_item() {
        for path in [
            r"C:\Program Files\h0x core\h0x-core.exe",
            r"\\?\C:\Users\A B\AppData\Local\Programs\h0x-core\h0x-core.exe",
            "/home/a b/.local/bin/h0x-core",
            r#"C:\odd "quoted" dir\h0x-core.exe"#,
        ] {
            let core = Scripted::new(&[NONE, LIVE], &[ready(LAN)]);
            let (code, _) = run_pair(&core, path, Mode::Lan);
            assert_eq!(code, 0, "{path}");
            assert_eq!(core.run_args(), expected_run(path, &["--lan"]), "{path}");
        }
    }

    #[test]
    fn pair_mode_args_lan_and_tailscale_have_no_yes() {
        let core = Scripted::new(&[NONE, LIVE], &[ready(LAN)]);
        assert_eq!(run_pair(&core, "h0x-core", Mode::Lan).0, 0);
        assert_eq!(core.run_args(), expected_run("h0x-core", &["--lan"]));

        let core = Scripted::new(&[NONE, LIVE], &[ready(TS)]);
        assert_eq!(run_pair(&core, "h0x-core", Mode::Tailscale).0, 0);
        assert_eq!(core.run_args(), expected_run("h0x-core", &["--tailscale"]));

        let core = Scripted::new(&[NONE, LIVE], &[ready(TUNNEL)]);
        assert_eq!(run_pair(&core, "h0x-core", Mode::Tunnel).0, 0);
        assert_eq!(
            core.run_args(),
            expected_run("h0x-core", &["--tunnel", "--yes"])
        );
    }

    #[test]
    fn pair_bridge_pair_args_are_exact() {
        let core = Scripted::new(&[LIVE], &[ready(LAN)]);
        assert_eq!(run_pair(&core, "h0x-core", Mode::Lan).0, 0);
        let calls = core.calls.borrow();
        let bridge: Vec<_> = calls.iter().filter(|c| c[0] == "bridge").collect();
        assert_eq!(bridge.len(), 1);
        assert_eq!(
            *bridge[0],
            s(&["bridge", "pair", "--transport", "web", "--link"])
        );
    }

    #[test]
    fn pair_running_same_mode_never_runs_or_kills() {
        for (line, mode) in [
            (LAN, Mode::Lan),
            (TS, Mode::Tailscale),
            (TUNNEL, Mode::Tunnel),
        ] {
            let core = Scripted::new(&[LIVE], &[ready(line)]);
            assert_eq!(run_pair(&core, "h0x-core", mode).0, 0, "{mode:?}");
            assert_eq!(core.count("run"), 0, "{mode:?}");
            assert_eq!(core.count("kill"), 0, "{mode:?}");
            assert_eq!(core.count("bridge"), 1, "{mode:?}");
        }
    }

    #[test]
    fn pair_running_other_mode_refuses_without_side_effects() {
        for (line, mode, running_name) in [
            (TS, Mode::Lan, "Tailscale"),
            (LAN, Mode::Tailscale, "same Wi-Fi"),
            (TUNNEL, Mode::Lan, "Cloudflare tunnel"),
        ] {
            let core = Scripted::new(&[LIVE], &[ready(line)]);
            let (code, out) = run_pair(&core, "h0x-core", mode);
            assert_eq!(code, 1, "{mode:?}");
            assert!(out.is_empty(), "{out}");
            for cmd in ["run", "kill", "bridge"] {
                assert_eq!(core.count(cmd), 0, "{cmd} for {mode:?}");
            }
            let core = Scripted::new(&[LIVE], &[ready(line)]);
            let err = ensure_panel(&core, "h0x-core", mode, &quick()).unwrap_err();
            assert!(err.contains("h0x-core kill h0x-bridge-web"), "{err}");
            assert!(err.contains(running_name), "{err}");
            assert!(err.contains(mode.name()), "{err}");
        }
    }

    #[test]
    fn pair_ls_malformed_or_empty_is_an_error_and_starts_nothing() {
        for bad in [
            (0, "", ""),
            (0, "not json", ""),
            (0, "{\"terminals\":[", ""),
            (0, "   \n", ""),
        ] {
            let core = Scripted::new(&[bad], &[ready(LAN)]);
            let (code, out) = run_pair(&core, "h0x-core", Mode::Lan);
            assert_eq!(code, 1, "{bad:?}");
            assert!(out.is_empty());
            assert_eq!(core.count("run"), 0, "{bad:?}");
            assert_eq!(core.count("bridge"), 0, "{bad:?}");
        }
        assert_eq!(
            panel_running(&Scripted::new(&[(0, "", "")], &[NOT_READY])).unwrap_err(),
            "could not read h0x-core's terminal list"
        );
    }

    #[test]
    fn pair_ls_failure_shows_core_message() {
        let core = Scripted::new(&[(3, "", "no server running\n")], &[NOT_READY]);
        let err = panel_running(&core).unwrap_err();
        assert!(err.contains("no server running"), "{err}");
        assert_eq!(run_pair(&core, "h0x-core", Mode::Lan).0, 1);
        assert_eq!(core.count("run"), 0);
    }

    #[test]
    fn pair_ls_without_terminals_or_other_names_starts_panel() {
        for list in [
            NONE,
            (0, r#"{}"#, ""),
            (0, r#"{"terminals":null}"#, ""),
            (
                0,
                r#"{"terminals":[{"name":"h0x-bridge-web2","state":"live"},{"name":"shell","state":"live"}]}"#,
                "",
            ),
        ] {
            let core = Scripted::new(&[list, LIVE], &[ready(LAN)]);
            assert_eq!(run_pair(&core, "h0x-core", Mode::Lan).0, 0, "{list:?}");
            assert_eq!(core.count("run"), 1, "{list:?}");
        }
    }

    #[test]
    fn pair_panel_listed_twice_counts_as_running_if_any_is_live() {
        let twice: Reply = (
            0,
            r#"{"terminals":[{"name":"h0x-bridge-web","state":"finished"},{"name":"h0x-bridge-web","state":"live"}]}"#,
            "",
        );
        assert!(panel_running(&Scripted::new(&[twice], &[NOT_READY])).unwrap());
        let core = Scripted::new(&[twice], &[ready(LAN)]);
        assert_eq!(run_pair(&core, "h0x-core", Mode::Lan).0, 0);
        assert_eq!(core.count("run"), 0);

        let both_done: Reply = (
            0,
            r#"{"terminals":[{"name":"h0x-bridge-web","state":"finished"},{"name":"h0x-bridge-web","state":"finished"}]}"#,
            "",
        );
        assert!(!panel_running(&Scripted::new(&[both_done], &[NOT_READY])).unwrap());
    }

    #[test]
    fn pair_panel_state_missing_is_not_finished() {
        // AC: running means `state != finished`; a missing state is not "finished".
        let missing: Reply = (0, r#"{"terminals":[{"name":"h0x-bridge-web"}]}"#, "");
        assert!(panel_running(&Scripted::new(&[missing], &[NOT_READY])).unwrap());
        let core = Scripted::new(&[missing], &[ready(LAN)]);
        assert_eq!(run_pair(&core, "h0x-core", Mode::Lan).0, 0);
        assert_eq!(core.count("run"), 0);
    }

    #[test]
    fn pair_ready_line_never_appears_times_out_with_zero_poll() {
        let wait = Wait {
            poll: Duration::ZERO,
            limit: Duration::ZERO,
        };
        let core = Scripted::new(&[NONE, LIVE], &[NOT_READY]);
        let err = ensure_panel(&core, "h0x-core", Mode::Lan, &wait).unwrap_err();
        assert!(err.contains("did not become ready"), "{err}");
        assert_eq!(core.count("bridge"), 0);

        let core = Scripted::new(&[NONE, LIVE], &[NOT_READY]);
        let mut out = Vec::new();
        assert_eq!(pair(&core, "h0x-core", Mode::Lan, &wait, &mut out), 1);
        assert!(out.is_empty());
        assert_eq!(core.count("bridge"), 0);
    }

    #[test]
    fn pair_ready_line_after_n_polls() {
        for n in [1usize, 3, 10] {
            let mut reads = vec![NOT_READY; n];
            reads.push(ready(TS));
            let core = Scripted::new(&[NONE, LIVE], &reads);
            let (code, out) = run_pair(&core, "h0x-core", Mode::Tailscale);
            assert_eq!(code, 0, "n={n}");
            assert_eq!(core.count("read"), n + 1, "n={n}");
            assert_eq!(core.count("bridge"), 1, "n={n}");
            assert!(out.contains("Scan QR"));
        }
    }

    #[test]
    fn pair_ready_line_among_other_output_and_crlf() {
        let noisy: &'static str = "\u{1b}[2Kstarting\r\nlistening\r\n{\"url\":\"http://192.168.1.5:8377/\",\"pair\":\"http://192.168.1.5:8377/#pair=x\",\"tunnel\":null}\r\n";
        let core = Scripted::new(&[NONE, LIVE], &[(0, noisy, "")]);
        assert_eq!(run_pair(&core, "h0x-core", Mode::Lan).0, 0);
        // A JSON line without url/pair is not the ready line.
        assert!(panel_info("{}\n{\"event\":\"x\"}\n[1,2]\n").is_none());
    }

    #[test]
    fn pair_terminal_finished_between_polls_is_an_error() {
        let core = Scripted::new(&[NONE, LIVE, LIVE, FINISHED], &[NOT_READY]);
        let err = ensure_panel(&core, "h0x-core", Mode::Lan, &quick()).unwrap_err();
        assert!(err.contains("stopped while starting"), "{err}");
        assert_eq!(core.count("bridge"), 0);
        assert_eq!(core.count("run"), 1);

        // Finished right after `run`, before the first poll.
        let core = Scripted::new(&[NONE, FINISHED], &[NOT_READY]);
        let (code, out) = run_pair(&core, "h0x-core", Mode::Lan);
        assert_eq!(code, 1);
        assert!(out.is_empty());
        assert_eq!(core.count("bridge"), 0);
    }

    #[test]
    fn pair_run_failure_shows_core_message_and_skips_pair() {
        let mut core = Scripted::new(&[NONE], &[NOT_READY]);
        core.run = (2, "", "error: a terminal named h0x-bridge-web exists\n");
        let err = ensure_panel(&core, "h0x-core", Mode::Lan, &quick()).unwrap_err();
        assert!(err.contains("could not start the phone panel"), "{err}");
        assert!(err.contains("h0x-bridge-web exists"), "{err}");
        assert_eq!(core.count("bridge"), 0);
        assert_eq!(core.count("read"), 0);
    }

    #[test]
    fn pair_core_spawn_io_error_is_exit_1() {
        for cmd in ["ls", "run", "read", "bridge"] {
            let mut core = Scripted::new(&[NONE, LIVE], &[ready(LAN)]);
            core.fail_io = Some(cmd);
            let (code, out) = run_pair(&core, "h0x-core", Mode::Lan);
            assert_eq!(code, 1, "{cmd}");
            assert!(out.is_empty(), "{cmd}: {out}");
        }
    }

    // ---- AC4: link output --------------------------------------------------

    #[test]
    fn pair_bridge_pair_unknown_argument_old_core_is_non_zero() {
        let mut core = Scripted::new(&[LIVE], &[ready(LAN)]);
        core.bridge = (2, "", "error: unexpected argument '--link' found\n");
        let (code, out) = run_pair(&core, "h0x-core", Mode::Lan);
        assert_eq!(code, 1);
        assert!(out.is_empty(), "{out}");
        let msg = core_error(
            "could not make a pairing link",
            &Out {
                code: 2,
                stdout: String::new(),
                stderr: "error: unexpected argument '--link' found\n".into(),
            },
        );
        assert!(msg.contains("unexpected argument '--link'"), "{msg}");
        // Core printed its error on stdout only: still shown.
        let msg = core_error(
            "x",
            &Out {
                code: 2,
                stdout: "unknown argument: --transport\n".into(),
                stderr: "  \n".into(),
            },
        );
        assert_eq!(msg, "x: unknown argument: --transport");
    }

    #[test]
    fn pair_output_is_core_link_once_plus_hint() {
        let core = Scripted::new(&[LIVE], &[ready(LAN)]);
        let (code, out) = run_pair(&core, "h0x-core", Mode::Lan);
        assert_eq!(code, 0);
        assert_eq!(
            out,
            "https://pc.example/#pair=CODE123\n[qr]\nexpires in 5 minutes\nOn your phone: Hyper-0x ADE -> Add machine -> Scan QR\n"
        );
        assert_eq!(out.matches("CODE123").count(), 1);
        // The panel's own pairing secret (from its ready line) is never echoed.
        assert!(!out.contains("PANELSECRET"), "{out}");
    }

    #[test]
    fn pair_output_never_leaks_panel_secret_or_core_stderr() {
        let mut core = Scripted::new(&[NONE, LIVE], &[NOT_READY, ready(TUNNEL)]);
        core.bridge = (0, "LINK-ONLY", "warning: token=STDERRSECRET\n");
        let (code, out) = run_pair(&core, "h0x-core", Mode::Tunnel);
        assert_eq!(code, 0);
        assert_eq!(
            out,
            "LINK-ONLY\nOn your phone: Hyper-0x ADE -> Add machine -> Scan QR\n"
        );
        assert!(!out.contains("PANELSECRET"));
        assert!(!out.contains("STDERRSECRET"));
    }

    #[test]
    fn pair_empty_bridge_output_still_ends_with_hint() {
        let mut core = Scripted::new(&[LIVE], &[ready(LAN)]);
        core.bridge = (0, "", "");
        let (code, out) = run_pair(&core, "h0x-core", Mode::Lan);
        assert_eq!(code, 0);
        assert!(
            out.ends_with("On your phone: Hyper-0x ADE -> Add machine -> Scan QR\n"),
            "{out:?}"
        );
        assert_eq!(out.matches("Scan QR").count(), 1);
    }

    // ---- mode detection ----------------------------------------------------

    fn line(url: &str, pair: &str, tunnel: &str) -> String {
        format!(r#"{{"url":"{url}","pair":"{pair}","tunnel":{tunnel}}}"#)
    }

    #[test]
    fn pair_cgnat_boundaries_decide_tailscale() {
        for (host, mode) in [
            ("100.64.0.1", Mode::Tailscale),
            ("100.127.255.255", Mode::Tailscale),
            ("100.100.100.100", Mode::Tailscale),
            ("100.63.255.255", Mode::Lan),
            ("100.128.0.1", Mode::Lan),
            ("100.0.0.1", Mode::Lan),
            ("10.64.0.1", Mode::Lan),
            ("192.168.1.5", Mode::Lan),
        ] {
            let url = format!("http://{host}:8377/");
            let l = line(&url, &format!("{url}#pair=x"), "null");
            assert_eq!(mode_of(&l), mode, "{host}");
        }
    }

    #[test]
    fn pair_ts_net_host_is_tailscale_case_insensitive() {
        let l = line("https://pc.tail1234.ts.net:8377/", "", "null");
        assert_eq!(mode_of(&l), Mode::Tailscale);
        // DNS names are case-insensitive.
        let l = line("https://PC.TAIL1234.TS.NET:8377/", "", "null");
        assert_eq!(mode_of(&l), Mode::Tailscale, "upper-case url host");
        let l = line(
            "http://192.168.1.5:8377/",
            "https://pc.Tail1234.Ts.Net/#pair=x",
            "null",
        );
        assert_eq!(mode_of(&l), Mode::Tailscale, "mixed-case pair host");
    }

    #[test]
    fn pair_trycloudflare_host_is_tunnel_without_tunnel_field() {
        let l = r#"{"url":"http://192.168.1.5:8377/","pair":"https://a-b-c.trycloudflare.com/#pair=x"}"#;
        assert_eq!(mode_of(l), Mode::Tunnel, "tunnel field absent");
        let l = line(
            "http://192.168.1.5:8377/",
            "https://a-b-c.trycloudflare.com/#pair=x",
            "null",
        );
        assert_eq!(mode_of(&l), Mode::Tunnel, "tunnel field null");
    }

    #[test]
    fn pair_tunnel_field_absent_or_null_is_not_tunnel() {
        let l = r#"{"url":"http://192.168.1.5:8377/","pair":"http://192.168.1.5:8377/#pair=x"}"#;
        assert_eq!(mode_of(l), Mode::Lan);
        assert_eq!(
            mode_of(&line("http://192.168.1.5:8377/", "", "null")),
            Mode::Lan
        );
        // Only `pair` (no `url`) is still a ready line.
        assert_eq!(
            mode_of(r#"{"pair":"https://x.ts.net/#pair=y"}"#),
            Mode::Tailscale
        );
    }

    #[test]
    fn pair_ready_line_with_and_without_explicit_mode_field() {
        // Core will add `"mode"` to the ready line; the detected mode must
        // match it whether or not the field is present.
        for (base, mode, name) in [
            (LAN, Mode::Lan, "lan"),
            (TS, Mode::Tailscale, "tailscale"),
            (TUNNEL, Mode::Tunnel, "tunnel"),
        ] {
            assert_eq!(mode_of(base), mode, "without mode: {name}");
            let with: &'static str =
                Box::leak(format!(r#"{{"mode":"{name}",{}"#, &base[1..]).into_boxed_str());
            assert_eq!(mode_of(with), mode, "with mode: {name}");
            let core = Scripted::new(&[LIVE], &[(0, with, "")]);
            assert_eq!(run_pair(&core, "h0x-core", mode).0, 0, "{name}");
        }
    }

    #[test]
    fn pair_explicit_mode_field_beats_url_guess() {
        // Tailscale-looking url, but core says lan.
        let l = r#"{"mode":"lan","url":"http://100.101.1.2:8377/","pair":"https://pc.tail.ts.net/#pair=x","tunnel":null}"#;
        assert_eq!(mode_of(l), Mode::Lan);
        // Core says tunnel although the tunnel url is not printed (yet).
        let l = r#"{"mode":"tunnel","url":"http://192.168.1.5:8377/","pair":"http://192.168.1.5:8377/#pair=x"}"#;
        assert_eq!(mode_of(l), Mode::Tunnel);
        // Core says tailscale with a LAN url.
        let l = r#"{"mode":"tailscale","url":"http://192.168.1.5:8377/","pair":"x","tunnel":null}"#;
        assert_eq!(mode_of(l), Mode::Tailscale);
    }

    #[test]
    fn pair_unknown_or_non_string_mode_falls_back_to_guess() {
        for mode in [r#""""#, r#""wifi""#, "null", "1", r#"["lan"]"#] {
            let l = format!(
                r#"{{"mode":{mode},"url":"http://100.64.0.1:8377/","pair":"x","tunnel":null}}"#
            );
            assert_eq!(mode_of(&l), Mode::Tailscale, "mode={mode}");
            let l = format!(
                r#"{{"mode":{mode},"url":"http://192.168.1.5:8377/","pair":"x","tunnel":"https://a.trycloudflare.com"}}"#
            );
            assert_eq!(mode_of(&l), Mode::Tunnel, "mode={mode}");
        }
    }

    #[test]
    fn pair_panel_in_local_or_vps_mode_is_refused_for_any_flag() {
        for (core_mode, name) in [("local", "this machine only"), ("vps", "your VPS")] {
            let line: &'static str = Box::leak(
                format!(r#"{{"mode":"{core_mode}","url":"http://127.0.0.1:8377/","pair":"x"}}"#)
                    .into_boxed_str(),
            );
            for wanted in [Mode::Lan, Mode::Tailscale, Mode::Tunnel] {
                let core = Scripted::new(&[LIVE], &[ready(line)]);
                let err = ensure_panel(&core, "h0x-core", wanted, &quick()).unwrap_err();
                assert!(err.contains(name), "{err}");
                assert!(err.contains("h0x-core kill h0x-bridge-web"), "{err}");
                for cmd in ["run", "kill", "bridge"] {
                    assert_eq!(core.count(cmd), 0, "{cmd} {core_mode} {wanted:?}");
                }
            }
        }
    }

    #[test]
    fn pair_local_and_vps_are_never_requestable() {
        for flag in ["--local", "--vps"] {
            assert!(parse_args(&s(&[flag])).is_err(), "{flag}");
        }
        for choice in ["4", "5"] {
            assert_eq!(parse_choice(choice), None, "{choice}");
        }
    }
}
