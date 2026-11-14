mod help_render;
pub(crate) mod help_topics;
mod run_args;
use clap::{Parser, Subcommand};
use paddock::spec::Network;
pub(crate) use run_args::{RunArgs, RunArgsCli};
use std::path::PathBuf;

pub(crate) mod app;
pub(crate) mod app_guest;
pub(crate) mod approver;
pub(crate) mod auth;
pub(crate) mod board;
pub(crate) mod catalog;
pub(crate) mod copy;
pub(crate) mod credentials;
pub(crate) mod device;
pub(crate) mod device_serve;
pub(crate) mod doctor_json;
pub(crate) mod env;
pub(crate) mod events;
pub(crate) mod exclave;
pub(crate) mod forage;
pub(crate) mod gateway;
pub(crate) mod gauge;
pub(crate) mod grants;
pub(crate) mod horse;
pub(crate) mod kv;
pub(crate) mod loft;
pub(crate) mod logins;
pub(crate) mod mac;
pub(crate) mod macvm;
pub(crate) mod mail;
pub(crate) mod monitor;
pub(crate) mod net;
pub(crate) mod pasture;
pub(crate) mod rules;
pub(crate) mod run;
pub(crate) mod setup;
pub(crate) mod shims;
pub(crate) mod skill;
pub(crate) mod spec;
pub(crate) mod split;
pub(crate) mod status;
pub(crate) mod storage;
pub(crate) mod tack;
pub(crate) mod timer;
pub(crate) mod tools;
pub(crate) mod train;
pub(crate) mod tui;
pub(crate) mod turnout;
pub(crate) mod update;
pub(crate) mod vm;
pub(crate) mod vm_run;
pub(crate) mod wait;
pub(crate) mod windows;
pub(crate) mod worktree;

#[derive(Parser)]
#[command(
    name = "paddock",
    version = paddock::VERSION_LONG,
    about = "Run a coding-agent harness with full auto-approval inside an isolated sandbox",
    long_about = None,
    after_help = "Examples:\n  paddock                     open the home screen (in a terminal)\n  paddock claude              start Claude Code in the current project\n  paddock codex ~/src/app     start Codex in another project\n  paddock explain claude      show every mount, variable and rule, and why\n  paddock doctor --escape     try to escape the sandbox and report the result"
)]
pub(crate) struct Cli {
    /// Show more log output: -v info, -vv debug, -vvv trace. PADDOCK_LOG=debug
    /// or PADDOCK_LOG=broker=debug sets levels too.
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub(crate) verbose: u8,
    /// Show only errors: -q hides info and warnings, -qq hides all but a
    /// fatal error. A question or an approval always shows.
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub(crate) quiet: u8,
    #[command(subcommand)]
    pub(crate) cmd: Cmd,
}

#[derive(Subcommand)]
pub(crate) enum Cmd {
    /// Review a live run in an independent trainer sandbox.
    Train(train::TrainArgs),
    /// Run commands on a configured peer.
    Exclave {
        #[command(subcommand)]
        cmd: exclave::ExclaveCmd,
    },
    /// Start a harness in a sandbox (the same as `paddock <harness>`).
    Run(RunArgs),
    /// Print the sandbox that `run` would start, with the origin of each entry.
    Explain {
        #[command(flatten)]
        run: RunArgs,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Open a shell in the sandbox that a harness would get.
    Shell(RunArgs),
    /// List the known harnesses and where they are installed.
    List {
        #[arg(long)]
        json: bool,
    },
    /// List the projects where sandboxes started recently.
    Recent {
        #[arg(long)]
        json: bool,
    },
    /// Focus the terminal window that runs a sandbox (Hyprland).
    /// Choose a recent project in the terminal, then start a harness there.
    Pick { harness: String },
    /// Create or remove launcher entries for every installed harness and app,
    /// in a "Paddock" folder of the menu.
    /// Make `claude`, `codex` and the other harness commands start in a sandbox in your shell
    Shims {
        #[command(subcommand)]
        cmd: shims::ShimsCmd,
    },
    /// Run an agent command as it is, in a sandbox: same arguments, folder,
    /// account and exit code (transparent mode). paddock adds no
    /// auto-approval flags. Commands without a profile run without a sandbox.
    #[command(after_help = run::WRAP_HELP)]
    Wrap {
        /// The command, after `--`.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    Launchers {
        #[command(subcommand)]
        cmd: shims::LaunchersCmd,
    },
    /// List the protected windows: app sandbox windows, window mode displays
    /// and the terminal windows of runs (Hyprland, and macOS without window
    /// mode). --mark gives them paddock's border, sage or amber by network
    /// level (on macOS: starts the marker).
    Windows {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        mark: bool,
        /// Focus this protected window (an address from --json). Not on
        /// macOS, where the shield menu in the menu bar does it.
        #[arg(long, value_name = "ADDRESS", hide = cfg!(target_os = "macos"))]
        focus: Option<String>,
    },
    /// Focus the terminal window, or the display window with --display, of a running sandbox (Hyprland).
    Focus {
        /// A sandbox id from `paddock ps`, or its short form such as 1a2b3c.
        id: String,
        /// Focus the nested display window of a sandbox in window mode instead.
        #[arg(long)]
        display: bool,
    },
    /// Show the MCP servers of a harness and whether each one runs in the
    /// sandbox, or run paddock's own MCP server: `paddock mcp mac`.
    #[command(args_conflicts_with_subcommands = true)]
    Mcp {
        #[command(subcommand)]
        serve: Option<McpServe>,
        harness: Option<String>,
        path: Option<PathBuf>,
    },
    /// Every project, ticket and agent run at a glance (see `paddock help board`).
    Board(board::BoardArgs),
    /// Several terminals in one window: sandbox runs, views, host shells
    /// and the board, each pane labeled sandbox or host by paddock.
    #[command(after_long_help = split::HELP)]
    Split(split::SplitArgs),
    /// The terminal interface: runs, approvals, mail and the board, with the
    /// keyboard or the mouse. `paddock tui --help` lists its options.
    /// `paddock` alone in a terminal opens its home screen.
    #[command(disable_help_flag = true)]
    Tui {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Computer use of a macOS guest session: screenshots, clicks, keys,
    /// text and its accessibility elements, as JSON. Never the host.
    /// `paddock mac view` shows the guest inline in the terminal.
    #[command(after_help = mac::MAC_HELP)]
    Mac(mac::MacArgs),
    /// List running sandboxes.
    Ps {
        #[arg(long)]
        json: bool,
        /// Show cgroup memory and largest processes.
        #[arg(long)]
        mem: bool,
    },
    /// Show what the sandbox boundary denied, grouped by kind and target.
    Boundary {
        /// A sandbox id from `paddock ps`, or its short form such as 1a2b3c.
        id: String,
        #[arg(long)]
        json: bool,
        /// Keep running and print each new denial.
        #[arg(long)]
        follow: bool,
    },
    /// Stop a running sandbox.
    Stop {
        /// A sandbox id from `paddock ps`, or its short form such as 1a2b3c.
        id: String,
    },
    /// Wait for runs to end, or for a done/blocked status with --status.
    Wait(wait::WaitArgs),
    /// Open a live view of a sandbox that runs without a terminal, in a new
    /// terminal window. Read-only unless --write.
    View {
        /// A sandbox id from `paddock ps`, or its short form such as 1a2b3c.
        id: String,
        /// Attach with the keyboard. In a detached run (`run --detach`) the
        /// keys go to the agent: you take over. In a logged one-shot run,
        /// they only scroll the view.
        #[arg(long)]
        write: bool,
        /// Print the last LINES lines of its output instead (default 40, at
        /// most 120: the tmux pane keeps 120 lines, the view log is read
        /// from its last 8 KiB), without control characters and without
        /// the empty lines of the screen. No window opens.
        #[arg(long, value_name = "LINES", num_args = 0..=1, default_missing_value = "40", conflicts_with = "write")]
        tail: Option<usize>,
        /// With --tail: print JSON (api_version paddock.view-tail/v1).
        #[arg(long, requires = "tail")]
        json: bool,
    },
    /// Freeze a running sandbox: it uses no CPU and keeps its memory until
    /// you thaw it.
    Freeze {
        /// A sandbox id from `paddock ps`, or its short form such as 1a2b3c.
        id: String,
        /// Also the sandboxes that it started.
        #[arg(long)]
        tree: bool,
        /// Why, for the audit log and for the other agents in paddock kv.
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// Thaw a frozen sandbox: it continues where it stopped.
    Thaw {
        /// A sandbox id from `paddock ps`, or its short form such as 1a2b3c.
        id: String,
        /// Also the sandboxes that it started.
        #[arg(long)]
        tree: bool,
    },
    /// Show the disk space of sandbox homes, images, worktrees and records.
    #[command(after_help = storage::DU_HELP)]
    Du {
        #[arg(long)]
        json: bool,
    },
    /// Remove paddock data that is no longer needed. A dry run unless --yes.
    #[command(after_help = storage::GC_HELP)]
    Gc {
        /// Remove the listed items. Without it, paddock only prints them.
        #[arg(long, short = 'y')]
        yes: bool,
        /// Also homes whose project is gone or that were not used for --older-than days.
        #[arg(long)]
        homes: bool,
        /// With --homes: the age in days of an unused home.
        #[arg(long, value_name = "DAYS", default_value_t = paddock::storage::DEFAULT_OLDER_THAN)]
        older_than: u64,
        /// With --homes: also desktop app homes. Their login is lost.
        #[arg(long)]
        include_app_logins: bool,
        /// Also paddock worktrees.
        #[arg(long)]
        worktrees: bool,
        /// Also share the data of identical files in the sandbox homes
        /// (btrfs, xfs, bcachefs). Reports the space it gets back.
        #[arg(long)]
        dedupe: bool,
        /// Also scratch projects (starts in the home folder through `paddock
        /// wrap`) that were not used for --older-than days. Their files are lost.
        #[arg(long)]
        scratch: bool,
        /// Also project snapshots and undo trash folders older than --older-than
        /// days. paddock removes the snapshots of a project that is gone without it.
        #[arg(long)]
        snapshots: bool,
        /// With --worktrees: also worktrees with unmerged commits or uncommitted changes.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// List the files a sandbox saved outside the project, and its project changes.
    #[command(after_help = storage::FILES_HELP)]
    Files {
        /// A sandbox id from `paddock ps` or an earlier run, or its short form such as
        /// 1a2b3c. Without it, every sandbox home with files.
        id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    #[command(flatten)]
    Copy(copy::CopyCmd),
    /// Take the last apply of a copy back, or bring the project back to
    /// its snapshot from before a sandbox started.
    Undo {
        /// A session id from `paddock undo --list`, such as 1a2b3c. Without it, the last
        /// session of this project.
        session: Option<String>,
        /// List the snapshots of this project.
        #[arg(long)]
        list: bool,
        /// Restore without a question.
        #[arg(long, short = 'y')]
        yes: bool,
        /// Also restore files that changed after the session ended.
        #[arg(long)]
        force: bool,
        /// With an apply to take back: print JSON (paddock.undo/v1).
        #[arg(long, requires = "yes")]
        json: bool,
    },
    /// Copy files from a sandbox home to the host, then remove the sandbox copy.
    Recover {
        /// A sandbox id from `paddock files`, or its short form such as 1a2b3c.
        id: String,
        /// Paths as `paddock files` shows them, such as Desktop/report.pdf.
        #[arg(required_unless_present = "all")]
        paths: Vec<String>,
        /// Recover every listed file.
        #[arg(long, conflicts_with = "paths")]
        all: bool,
        /// Put the files in this directory instead of the same path under your home.
        #[arg(long)]
        to: Option<PathBuf>,
        /// Leave the sandbox copy in place.
        #[arg(long)]
        keep: bool,
    },
    /// Delete files from the recovery folders of a sandbox home. For a run
    /// on a copy: drop changes from the copy, or the whole copy without PATHS.
    Discard {
        /// A sandbox id from `paddock files`, or its short form such as 1a2b3c.
        id: String,
        paths: Vec<String>,
        #[arg(long, conflicts_with = "paths")]
        all: bool,
        /// The files of the sandbox home, also for a run on a copy.
        #[arg(long)]
        home: bool,
        /// For a copy: discard without a question.
        #[arg(long, short = 'y')]
        yes: bool,
        /// For a copy: print JSON (paddock.discard/v1).
        #[arg(long, requires = "yes")]
        json: bool,
    },
    /// Check dependencies, or try to escape the sandbox with --escape.
    Doctor {
        #[arg(long)]
        escape: bool,
        /// With --escape: probe the device sandbox of this [devices.NAME]
        /// table instead of an agent sandbox. The probe runs as the device
        /// program, with the profile of the table.
        #[arg(long, requires = "escape", value_name = "NAME")]
        device: Option<String>,
        #[arg(long, default_value = "auto")]
        backend: String,
        #[arg(long, default_value = "none")]
        network: Network,
        /// Also test the headless display and screenshots.
        #[arg(long)]
        gui: bool,
        /// Test the nested compositor window instead of the headless display.
        #[arg(long)]
        window: bool,
        /// Test app mode: the restricted Wayland socket and the session bus.
        #[arg(long)]
        app: bool,
        /// With --app: the session bus to test, private (the default) or
        /// host-filtered.
        #[arg(long, requires = "app", value_parser = ["private", "host-filtered"])]
        bus: Option<String>,
        /// inherit (the default) or clean.
        #[arg(long, default_value = "inherit", value_parser = ["inherit", "clean"])]
        env: String,
        /// Also check that DNS and HTTPS work from inside.
        #[arg(long)]
        online: bool,
        /// Print a diagnostic report for bug reports: version, doctor output
        /// and recent paddock warnings from the journal. Names, paths,
        /// variable values and tokens are removed.
        #[arg(long, conflicts_with = "escape")]
        report: bool,
        /// With --report: write the report to this file instead of stdout.
        #[arg(long, requires = "report")]
        output: Option<PathBuf>,
        /// With --report: replace every host name of the macOS guest's
        /// firewall rules and connection logs with host-N.
        #[arg(long, requires = "report")]
        no_hosts: bool,
        /// The prerequisites of app mode on macOS as JSON, for the launcher.
        #[arg(long, conflicts_with_all = ["escape", "report", "device", "backend"])]
        json: bool,
    },
    /// First-run setup: packages, shell commands, launchers, the bar widget,
    /// the default backend and app folders. Each step says what it changes
    /// and how to undo it. A second run changes nothing unless asked.
    Setup {
        /// Ask nothing: only the flags below change something.
        #[arg(long, short = 'y')]
        yes: bool,
        /// Make the sandbox the default for harness commands in bash and zsh.
        #[arg(long, conflicts_with = "no_shims")]
        shims: bool,
        #[arg(long)]
        no_shims: bool,
        /// Add the Paddock launcher folder to the app menu.
        #[arg(long, conflicts_with = "no_launchers")]
        launchers: bool,
        #[arg(long)]
        no_launchers: bool,
        /// Add the Omarchy bar widget.
        #[arg(long, conflicts_with = "no_plugin")]
        plugin: bool,
        #[arg(long)]
        no_plugin: bool,
        /// Make a loft for every project ([loft] auto = true).
        #[arg(long, conflicts_with = "no_loft")]
        loft: bool,
        #[arg(long)]
        no_loft: bool,
        /// The default backend: auto, bwrap, podman, docker, srt or seatbelt (macOS).
        #[arg(long)]
        backend: Option<String>,
        /// Save a workspace folder for an app, as NAME=DIR. Repeat it for
        /// more folders.
        #[arg(long = "app", value_name = "NAME=DIR")]
        apps: Vec<String>,
    },
    /// Update paddock to the latest GitHub release, and the bar widget.
    ///
    /// Release binaries exist for Linux on x86_64 and aarch64. On another
    /// architecture, build paddock from source with cargo.
    Update {
        /// Only show whether a newer release exists, and what an update does.
        #[arg(long)]
        check: bool,
        /// Update without asking.
        #[arg(long, short = 'y', conflicts_with = "check")]
        yes: bool,
        /// Only install the terminal interface of this paddock version.
        #[arg(long, conflicts_with_all = ["check", "yes"])]
        tui: bool,
    },
    /// Show or change which host environment variables a sandbox inherits.
    Env {
        #[command(subcommand)]
        cmd: env::EnvCmd,
    },
    /// Manage the credentials that sandboxes use.
    Auth {
        #[command(subcommand)]
        cmd: auth::AuthCmd,
    },
    /// Approve the access that a project's paddock.toml asks for.
    Approve { path: Option<PathBuf> },
    /// Write a commented paddock.toml into a project.
    Init { path: Option<PathBuf> },
    /// Inside a sandbox: ask the host to do something (see `paddock-host --help`).
    #[command(hide = true, disable_help_flag = true)]
    Host {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Follow the live state of app mode (sessions, questions, grants, the
    /// golden build, free space) as line-delimited JSON with --json.
    Events(events::EventsArgs),
    /// List or answer requests that sandboxes sent to the host.
    #[command(after_help = approver::APPROVALS_HELP)]
    Approvals {
        /// Print JSON (api_version paddock.approvals/v1).
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        cmd: Option<approver::ApprovalsCmd>,
    },
    /// Pastures: sandboxes that you put together (--pasture NAME). They
    /// share paddock kv and the folder /pasture.
    Pasture {
        #[command(subcommand)]
        cmd: pasture::PastureCmd,
    },
    /// How much of each account's limits is used, how fast, and whether it
    /// runs out before it resets.
    Forage {
        /// Agents to show (claude, codex, ...). Default: all with numbers.
        agents: Vec<String>,
        /// Ask for fresh numbers first (at most once in 5 minutes each).
        #[arg(long)]
        refresh: bool,
        #[arg(long)]
        json: bool,
    },
    /// Timers of the running sandboxes: how long a task has run, and how
    /// long it may.
    Timer {
        #[command(subcommand)]
        cmd: timer::TimerCmd,
    },
    /// The network of every subject: status, rules, the connection log,
    /// the mode, why a connection is allowed or denied, and a check of
    /// every rule source.
    #[command(after_help = net::NET_HELP)]
    Net {
        #[command(subcommand)]
        cmd: Option<net::NetCmd>,
    },
    /// What the monitoring found in the running sandboxes (tunnels, large
    /// uploads, new credential files), and which projects stay quiet.
    #[command(after_help = monitor::MONITOR_HELP)]
    Monitor {
        #[command(subcommand)]
        cmd: monitor::MonitorCmd,
    },
    /// The OAuth logins that paddock keeps outside the sandboxes (Codex).
    Logins {
        #[command(subcommand)]
        cmd: logins::LoginsCmd,
    },
    /// The credentials registered in [credentials] of the user
    /// configuration, and how often each was delivered. Never a value.
    Credentials {
        #[command(subcommand)]
        cmd: credentials::CredentialsCmd,
    },
    /// Secrets in environment variables for allowlisted programs.
    Tack {
        #[command(subcommand)]
        cmd: tack::TackCmd,
    },
    /// The devices of /dev/paddock: list, show, add one, the example
    /// script, the budgets and the ledger of paid devices.
    #[command(alias = "devices")]
    Device {
        #[command(subcommand)]
        cmd: device::DeviceCmd,
    },
    /// The mailbox of a run: send messages to its agent and watch what it
    /// sends back, with paddock's events (ended, gone, idle, card waiting).
    Mail {
        #[command(subcommand)]
        cmd: mail::MailCmd,
    },
    /// Read what agents wrote to paddock kv, and free their leases.
    Kv {
        #[command(subcommand)]
        cmd: kv::KvCmd,
    },
    /// Show the audit log of host requests.
    Log {
        /// Print one JSON object per line.
        #[arg(long)]
        json: bool,
        /// How many recent entries to show.
        #[arg(short = 'n', long, default_value_t = 20)]
        lines: usize,
    },
    /// Experimental: the sessions of runs in horse mode, their DNA and the registry.
    #[command(hide = true)]
    Horse {
        #[command(subcommand)]
        cmd: horse::HorseCmd,
    },
    /// The loft: a private store with its own history for the agents' notes, instruction files and specs of a repository.
    Loft {
        #[command(subcommand)]
        cmd: loft::LoftCmd,
    },
    /// How far a Spec Kit feature is: done with evidence, new and reopened tasks, open ages, and a forecast of its finish date with a burn-up chart.
    Gauge(gauge::GaugeArgs),
    /// Inspect scheduled host jobs.
    Turnout {
        #[command(subcommand)]
        cmd: turnout::TurnoutCmd,
    },
    /// Spec Kit projects: the tasks of the active feature, and the external spec store.
    Spec {
        #[command(subcommand)]
        cmd: spec::SpecCmd,
    },
    /// The git worktrees that paddock made for --worktree runs and apps: list, merge or remove them.
    Worktree {
        #[command(subcommand)]
        cmd: worktree::WorktreeCmd,
    },
    /// Run desktop agent apps (ChatGPT/Codex, Claude, VS Code, flatpak apps) in a sandbox.
    #[command(after_help = app::APP_HELP)]
    App {
        #[command(subcommand)]
        cmd: app::AppCmd,
    },
    /// Configure an agent that answers host requests in your place.
    #[command(after_help = approver::APPROVER_HELP)]
    Approver {
        #[command(subcommand)]
        cmd: approver::ApproverCmd,
    },
    /// Print the paddock-host skill for agents, or install it.
    Skill {
        #[command(subcommand)]
        cmd: Option<skill::SkillCmd>,
    },
    /// Inside an app sandbox: start the app with links that the host hands over.
    #[command(hide = true)]
    Inbound,
    /// Inside an app sandbox: the link and notification services on its private bus.
    #[command(hide = true)]
    Portal,
    /// On macOS: what the end of a Seatbelt run sees in /private/tmp.
    #[command(hide = true)]
    Tmp {
        #[command(subcommand)]
        cmd: TmpCmd,
    },
    /// On macOS: mark the windows of app sandboxes with a frame, a badge and
    /// a menu bar item. paddock starts this with an app sandbox.
    #[command(hide = true)]
    Mark,
    /// On the host: run one child sandbox that another sandbox asked for
    /// (`paddock-host spawn`). The parent's paddock starts this.
    #[command(hide = true)]
    SpawnChild { job: PathBuf },
    /// The pane of a detached run (`paddock run --detach`). paddock starts
    /// this in its tmux session.
    #[command(hide = true)]
    DetachRun { job: PathBuf },
    /// The helper in each pane of `paddock split`. paddock starts this.
    #[command(hide = true)]
    SplitPane { job: PathBuf },
    /// The layout hook of `paddock split`: tmux starts this when a
    /// terminal attaches to the split or changes its size.
    #[command(hide = true)]
    SplitLayout { tmux: PathBuf, sock: PathBuf },
    /// After a sandbox ends: share the data of identical files of its home
    /// with the other homes, within a time limit. paddock starts this.
    #[command(hide = true)]
    DedupeHome { home: PathBuf },
    /// The automatic cleanup: merged worktrees, idle build output, old
    /// snapshots and build caches. `paddock run` starts this.
    #[command(hide = true)]
    GcAuto {
        /// Run even when the last pass started less than an hour ago.
        #[arg(long)]
        now: bool,
        /// Only the build caches, after a sandbox ended.
        #[arg(long)]
        build_cache: bool,
    },
    /// After a bwrap sandbox ends: copy the verified new packages of the
    /// project's cache layers into the shared layers. paddock starts this.
    #[command(hide = true)]
    PromoteCaches {
        project: PathBuf,
        /// The crates.io sparse index. Tests only: a local server.
        #[arg(long)]
        crates_index: Option<String>,
        /// The Go checksum database. Tests only: a local server.
        #[arg(long)]
        sumdb: Option<String>,
    },
    /// Update the launcher entries, the Omarchy menu and the shell shims to
    /// the harnesses installed now. Only the parts that are turned on.
    Refresh {
        /// Print nothing, and only add entries: the run that a harness start
        /// begins.
        #[arg(long)]
        background: bool,
    },
    /// Named host tools ([host.tools]): suggest blocks from the audit log.
    Tools {
        #[command(subcommand)]
        cmd: tools::ToolsCmd,
    },
    /// The executor of approved host requests (install, remove, status),
    /// and the sandboxed gateways of gateway agents: `paddock gateway
    /// openclaw start|stop|status|logs`.
    Gateway {
        #[command(subcommand)]
        cmd: gateway::GatewayCmd,
    },
    /// The supervisor of one sandboxed agent gateway (started by `paddock
    /// gateway NAME start` through systemd, launchd or a detached process).
    #[command(hide = true)]
    GatewayServe { name: String },
    /// The executor of approved host requests (started by paddock or by
    /// systemd socket activation).
    #[command(hide = true)]
    Gatewayd {
        /// Exit after this many seconds without a connection.
        #[arg(long, default_value_t = 120)]
        idle: u64,
    },
    /// The Omarchy agents panel's `omarchy-agent-usage-update`, through
    /// paddock: a login that a sandbox holds is checked from paddock's side.
    #[command(hide = true)]
    OmarchyUsageUpdate {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The shared instance of a device (`scope = "shared"`): one per user,
    /// started by the first broker that needs it or by socket activation.
    #[command(hide = true)]
    Deviced {
        /// The device name: [devices.NAME] of the user configuration.
        name: String,
        /// The socket to serve on (default: the shared socket of the
        /// device). systemd and launchd pass the socket themselves.
        #[arg(long)]
        socket: Option<PathBuf>,
        /// The sandbox that owns the instance on a host without a user
        /// manager: the instance ends with that run.
        #[arg(long, value_name = "ID")]
        owner: Option<String>,
        /// The systemd unit that runs the instance, for the state file.
        #[arg(long, value_name = "UNIT")]
        unit: Option<String>,
    },
    /// The supervisor of a device program behind a Unix socket (HTTP/1.1):
    /// forks an exec program per request, or proxies to a serve program.
    /// The broker starts this in a device sandbox or on the host.
    #[command(hide = true, name = "device-serve")]
    DeviceServe(device_serve::DeviceServeArgs),
    /// Inside a container sandbox: pass connections to the host proxy socket.
    #[command(hide = true)]
    Relay {
        #[arg(long)]
        listen: String,
        #[arg(long)]
        socket: PathBuf,
        #[arg(long)]
        forward: Vec<u16>,
        #[arg(long)]
        ready_file: Option<PathBuf>,
    },
    /// The VM backend on macOS: its guest files and the running VM.
    Vm {
        #[command(subcommand)]
        cmd: vm::VmCmd,
    },
    /// The macOS guest of app mode: the golden image that `paddock app
    /// run` clones per app (macOS, Apple silicon).
    Macvm {
        #[command(subcommand)]
        cmd: macvm::MacvmCmd,
    },
    /// In the guest of the VM backend: the agent that starts the runs. The
    /// init of the guest starts it.
    #[command(hide = true)]
    VmAgent(vm_run::AgentArgs),
    /// The launch of a run on the VM backend. paddock starts this.
    #[command(hide = true)]
    VmAttach { job: PathBuf },
    /// The supervisor of the VM. paddock starts this.
    #[command(hide = true)]
    VmServe { project: PathBuf },
    #[command(external_subcommand)]
    External(Vec<String>),
}

/// The MCP servers of paddock itself.
#[derive(Subcommand, Debug, Clone)]
pub(crate) enum McpServe {
    /// Computer use of a macOS guest session on stdio: the tools of
    /// `paddock mac` (screenshot, click, type, key, elements, ...).
    Mac(mac::PickArgs),
}

#[cfg(test)]
mod doctor_json_conflict_tests;

/// `paddock tmp`: the fixed names in /private/tmp of Seatbelt runs.
#[derive(clap::Subcommand, Debug)]
pub enum TmpCmd {
    /// Print the records, the last release, and for each process of the
    /// user what the kernel tells about its sandbox. It stops nothing.
    Debug {
        /// Only this run.
        run: Option<String>,
    },
}
