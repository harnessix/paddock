use anyhow::Result;
use clap::Parser;
use paddock::env::HostEnv;

mod cli;
mod launcher_protocol;
use cli::{Cli, Cmd};

fn main() {
    // The exec wrapper of tack's protect = "uid" (tack/wrap.rs): a link to
    // this binary in the wrapper folder. Before anything else, so the
    // program's arguments are not read as paddock's.
    #[cfg(target_os = "linux")]
    if let Some(code) = paddock::tack::wrap::intercept() {
        std::process::exit(code);
    }
    // The query of paddock for Mac (launcher_protocol.rs): before host
    // detection, config, refresh and cleanup, so it reads and starts nothing.
    let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let code = launcher_protocol::dispatch(
        &argv,
        &mut std::io::stdout(),
        &mut std::io::stderr(),
        || normal_main(&argv),
    );
    std::process::exit(code);
}

fn normal_main(argv: &[std::ffi::OsString]) -> i32 {
    // The start of a sandbox in a scope of its own (freeze.rs): stop, let
    // paddock move this process into the scope, then become the sandbox.
    // Before anything else, so the environment and the arguments pass as
    // they are.
    if argv
        .get(1)
        .is_some_and(|a| a == paddock::freeze::SCOPE_EXEC)
        && argv.len() > 2
    {
        std::process::exit(paddock::freeze::scope_exec(&argv[2..]));
    }
    // A sandbox start from a shell with no_new_privs starts again without
    // it (cleanstart.rs); a nested user namespace fails with the flag.
    if let Some(code) = paddock::cleanstart::again(&argv[1..]) {
        std::process::exit(code);
    }
    if let Some(code) = cli::help_topics::handle(argv) {
        std::process::exit(code);
    }
    // `paddock` alone on a terminal opens the home screen of the interface.
    let home = cli::tui::home(argv).unwrap_or_else(real_main);
    match home {
        Ok(code) => code,
        Err(e) => {
            eprintln!("paddock: {e:#}");
            2
        }
    }
}

fn real_main() -> Result<i32> {
    // Exit quietly when stdout is closed, for example by `| head`.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    // macOS starts with 256 open files; the device servers need more.
    paddock::platform::nofile::raise();
    let cli = Cli::parse();
    paddock::logging::init(i32::from(cli.verbose) - i32::from(cli.quiet));
    paddock::note::set_quiet(cli.quiet);
    if let Cmd::Inbound = &cli.cmd {
        return cli::app::inbound();
    }
    if let Cmd::Portal = &cli.cmd {
        return cli::app::portal();
    }
    if let Cmd::Host { args } = &cli.cmd {
        return Ok(paddock::hostcli::main(args));
    }
    // Before HostEnv::detect: the pane takes the caller's environment.
    if let Cmd::DetachRun { job } = &cli.cmd {
        return cli::run::detach_run(job);
    }
    if let Cmd::SplitPane { job } = &cli.cmd {
        return cli::split::pane_main(job);
    }
    if let Cmd::SplitLayout { tmux, sock } = &cli.cmd {
        return cli::split::layout_main(tmux, sock);
    }
    // In a device sandbox there is no home and no runtime folder.
    if let Cmd::DeviceServe(a) = &cli.cmd {
        return cli::device_serve::run(a);
    }
    if let Cmd::Relay {
        listen,
        socket,
        forward,
        ready_file,
    } = &cli.cmd
    {
        return cli::run::relay(listen, socket, forward, ready_file.as_deref());
    }
    // tackd: root, started by the service manager, before HostEnv::detect.
    if let Cmd::Tack {
        cmd: cli::tack::TackCmd::Serve,
    } = &cli.cmd
    {
        return paddock::tack::daemon::main(&paddock::tack::service::Paths::system());
    }
    // An ACL grant that tackd runs as the user, with an empty environment.
    if let Cmd::Tack {
        cmd: cli::tack::TackCmd::AclGrant,
    } = &cli.cmd
    {
        return cli::tack::acl_grant();
    }
    // In the guest: before HostEnv::detect, as root without a home.
    let cmd = match cli.cmd {
        Cmd::VmAgent(a) => return cli::vm_run::vm_agent(a),
        other => other,
    };
    let env = HostEnv::detect()?;
    // First contact: a new installation gets manual approvals (MANUAL2).
    paddock::approvals::note_new_installation(&env);
    paddock::eventstream::init(&env);
    paddock::privfs::secure_roots(&env);
    // macOS: what a run that paddock could not end (kill -9) left in
    // /private/tmp, and its processes, go at the next command (TMP1-F2).
    if std::env::var_os("PADDOCK").is_none() && !matches!(cmd, Cmd::Tmp { .. }) {
        paddock::tmpclaim::host::sweep(&env);
    }
    // A harness start: bring the menu and the shims up to date in the
    // background when harnesses or paddock changed.
    if matches!(
        cmd,
        Cmd::Run(_) | Cmd::External(_) | Cmd::Wrap { .. } | Cmd::Shell(_)
    ) {
        paddock::refresh::spawn_if_changed(&env);
    }
    match cmd {
        Cmd::Relay { .. }
        | Cmd::DeviceServe(_)
        | Cmd::Host { .. }
        | Cmd::Inbound
        | Cmd::Portal
        | Cmd::DetachRun { .. }
        | Cmd::SplitPane { .. }
        | Cmd::SplitLayout { .. } => unreachable!(),
        Cmd::Train(args) => cli::train::run(&env, args),
        Cmd::Exclave { cmd } => cli::exclave::run(&env, cmd),
        Cmd::SpawnChild { job } => cli::run::spawn_child(&env, job),
        Cmd::Vm { cmd } => cli::vm::run(&env, cmd),
        Cmd::Macvm { cmd } => cli::macvm::run(&env, cmd),
        Cmd::VmAgent(_) => unreachable!(),
        Cmd::VmAttach { job } => cli::vm_run::vm_attach(&env, job),
        Cmd::VmServe { project } => cli::vm_run::vm_serve(&env, project),
        Cmd::Mark => paddock::mark::main(&env),
        Cmd::Events(a) => cli::events::run(&env, a),
        Cmd::Approvals { json, cmd } => cli::approver::approvals(&env, json, cmd),
        Cmd::Worktree { cmd } => cli::worktree::run(&env, cmd),
        Cmd::Spec { cmd } => cli::spec::run(&env, cmd),
        Cmd::Gauge(a) => cli::gauge::run(&env, a),
        Cmd::Turnout { cmd } => cli::turnout::run(&env, cmd),
        Cmd::Loft { cmd } => cli::loft::run(&env, cmd),
        Cmd::Horse { cmd } => cli::horse::run(&env, cmd),
        Cmd::Log { json, lines } => cli::approver::log(&env, json, lines),
        Cmd::Approver { cmd } => cli::approver::run(&env, cmd),
        Cmd::App { cmd } => cli::app::run(&env, cmd),
        Cmd::Skill { cmd } => cli::skill::run(&env, cmd),
        Cmd::Run(a) => cli::run::run(&env, a),
        Cmd::Shell(a) => cli::run::shell(&env, a),
        Cmd::Explain { run, json } => cli::run::explain(&env, &run, json).map(|_| 0),
        Cmd::External(argv) => cli::run::external(&env, argv),
        Cmd::Mcp {
            serve: Some(cli::McpServe::Mac(pick)),
            ..
        } => cli::mac::mcp(&env, &pick),
        Cmd::Mcp {
            harness: Some(harness),
            path,
            ..
        } => cli::catalog::mcp(&env, harness, path),
        Cmd::Mcp { .. } => {
            eprintln!("paddock mcp: name a harness (paddock mcp claude), or run paddock mcp mac");
            Ok(2)
        }
        Cmd::Mac(a) => cli::mac::run(&env, a),
        Cmd::Env { cmd } => cli::env::run(&env, cmd),
        Cmd::List { json } => cli::catalog::list(&env, json),
        Cmd::Recent { json } => cli::catalog::recent(&env, json),
        Cmd::Pick { harness } => cli::catalog::pick_cmd(&env, harness),
        Cmd::Tools { cmd } => cli::tools::run(&env, cmd),
        Cmd::Gateway { cmd } => cli::gateway::run(&env, cmd),
        Cmd::Gatewayd { idle } => cli::gateway::gatewayd(&env, idle),
        Cmd::GatewayServe { name } => paddock::agentgw::serve::main(&env, &name),
        Cmd::Deviced {
            name,
            socket,
            owner,
            unit,
        } => paddock::devices::shared::deviced::main(
            &env,
            &name,
            socket,
            owner.as_deref(),
            unit.as_deref(),
        ),
        Cmd::Refresh { background } => cli::shims::refresh(&env, background),
        Cmd::OmarchyUsageUpdate { args } => cli::shims::omarchy_usage_update(&env, args),
        Cmd::Wrap { command } => cli::run::wrap(env, command),
        Cmd::Shims { cmd } => cli::shims::run(&env, cmd),
        Cmd::Launchers { cmd } => cli::shims::launchers(&env, cmd),
        Cmd::Windows { json, mark, focus } => cli::windows::windows(&env, json, mark, focus),
        Cmd::Focus { id, display } => {
            cli::windows::focus(&env, paddock::ids::resolve(&env, &id)?, display)
        }
        Cmd::Freeze { id, tree, reason } => {
            cli::status::freeze(&env, paddock::ids::resolve(&env, &id)?, tree, reason)
        }
        Cmd::Thaw { id, tree } => cli::status::thaw(&env, paddock::ids::resolve(&env, &id)?, tree),
        Cmd::Tui { args } => cli::tui::run(&env, args),
        Cmd::Board(a) => cli::board::run(&env, a),
        Cmd::Split(a) => cli::split::run(&env, a),
        Cmd::Ps { json, mem } => cli::status::ps(&env, json, mem),
        Cmd::Files { id, json } => cli::storage::files_cmd(
            &env,
            id.as_deref()
                .map(|s| paddock::ids::resolve(&env, s))
                .transpose()?
                .as_deref(),
            json,
        ),
        Cmd::Copy(cmd) => cli::copy::run(&env, cmd),
        Cmd::Undo {
            session,
            list,
            yes,
            force,
            json,
        } => {
            // The last apply of a copy first, when it is the newest action.
            let copy = match session {
                None => cli::copy::undo(&env, list, yes, force, json)?,
                Some(_) => None,
            };
            match copy {
                Some(code) => Ok(code),
                None => cli::storage::undo(&env, session, list, yes, force),
            }
        }
        Cmd::Kv { cmd } => cli::kv::run(&env, cmd),
        Cmd::Mail { cmd } => cli::mail::run(&env, cmd),
        Cmd::Tmp {
            cmd: cli::TmpCmd::Debug { run },
        } => paddock::tmpclaim::host::debug(&env, run.as_deref()).map(|()| 0),
        Cmd::Du { json } => cli::storage::du_cmd(&env, json),
        Cmd::Gc {
            yes,
            homes,
            older_than,
            include_app_logins,
            worktrees,
            force,
            scratch,
            dedupe,
            snapshots,
            json,
        } => cli::storage::gc(
            &env,
            yes,
            homes,
            older_than,
            include_app_logins,
            worktrees,
            force,
            scratch,
            dedupe,
            snapshots,
            json,
        ),
        Cmd::DedupeHome { home } => cli::storage::dedupe_home(&env, &home),
        Cmd::GcAuto { now, build_cache } => cli::storage::gc_auto(&env, now, build_cache),
        Cmd::PromoteCaches {
            project,
            crates_index,
            sumdb,
        } => cli::storage::promote_caches(&env, &project, crates_index, sumdb),
        Cmd::Recover {
            id,
            paths,
            all,
            to,
            keep,
        } => cli::storage::recover_cmd(
            &env,
            &paddock::ids::resolve(&env, &id)?,
            paths,
            all,
            to.as_deref(),
            keep,
        ),
        Cmd::Discard {
            id,
            paths,
            all,
            home,
            yes,
            json,
        } => {
            let copy = match home {
                false => cli::copy::discard(&env, &id, &paths, yes, json)?,
                true => None,
            };
            match copy {
                Some(code) => Ok(code),
                None if paths.is_empty() && !all => {
                    anyhow::bail!("name the files to delete, or --all")
                }
                None => {
                    cli::storage::discard_cmd(&env, &paddock::ids::resolve(&env, &id)?, paths, all)
                }
            }
        }
        Cmd::Pasture { cmd } => cli::pasture::run(&env, cmd),
        Cmd::Forage {
            agents,
            refresh,
            json,
        } => cli::forage::run(&env, agents, refresh, json),
        Cmd::Monitor { cmd } => cli::monitor::run(&env, cmd),
        Cmd::Net { cmd } => cli::net::run(&env, cmd),
        Cmd::Device { cmd } => cli::device::run(&env, cmd),
        Cmd::Timer { cmd } => cli::timer::run(&env, cmd),
        Cmd::Logins { cmd } => cli::logins::run(&env, cmd),
        Cmd::Credentials { cmd } => cli::credentials::run(&env, cmd),
        Cmd::Tack { cmd } => cli::tack::run(&env, cmd),
        Cmd::Boundary { id, json, follow } => {
            cli::status::boundary(&env, paddock::ids::resolve(&env, &id)?, json, follow)
        }
        Cmd::Stop { id } => cli::storage::stop(&env, &paddock::ids::resolve(&env, &id)?),
        Cmd::Wait(args) => cli::wait::run(&env, args.ids, args.any, args.status, args.timeout),
        Cmd::View {
            id,
            tail: Some(n),
            json,
            ..
        } => cli::status::view_tail(&env, &paddock::ids::resolve(&env, &id)?, n, json),
        Cmd::View { id, write, .. } => {
            cli::status::view(&env, paddock::ids::resolve(&env, &id)?, write)
        }
        Cmd::Doctor { json: true, .. } => cli::doctor_json::run(&env),
        Cmd::Doctor {
            escape,
            device,
            backend,
            network,
            gui,
            window,
            app,
            bus,
            online,
            env: env_mode,
            report,
            output,
            no_hosts,
            json: false,
        } => cli::setup::doctor(
            &env, escape, device, backend, network, gui, window, app, bus, env_mode, online,
            report, output, no_hosts,
        ),
        Cmd::Setup {
            yes,
            shims,
            no_shims,
            launchers,
            no_launchers,
            plugin,
            no_plugin,
            loft,
            no_loft,
            backend,
            apps,
        } => cli::setup::setup(
            &env,
            yes,
            shims,
            no_shims,
            launchers,
            no_launchers,
            plugin,
            no_plugin,
            (loft, no_loft),
            backend,
            apps,
        ),
        Cmd::Update { check, yes, tui } => cli::update::run(&env, check, yes, tui),
        Cmd::Auth { cmd } => cli::auth::run(&env, cmd),
        Cmd::Approve { path } => cli::setup::approve(&env, path),
        Cmd::Init { path } => cli::setup::init(path),
    }
}
