//! aspen — the Aspen node daemon and CLI.
//!
//! P0: the node layer (session manager, bus store, delivery engine) driven
//! by dev harness commands. The daemon proper (API/WS, SPA) lands next.

use std::io::Write as _;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use clap::{Parser, Subcommand};

use aspen_core::SessionEvent;
use aspen_node::{Node, SpawnOpts};

mod api;
mod autostart;
mod backup;
mod keeper;
#[cfg(unix)]
mod litestream;
mod login;
mod meshops;
mod onenode;
mod relayhost;
mod status;
mod terms;
mod tlsserve;
mod update;

const LONG_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("ASPEN_GIT_SHA"),
    ", built ",
    env!("ASPEN_BUILD_DATE"),
    ")"
);

#[derive(Parser)]
#[command(name = "aspen", version, long_version = LONG_VERSION, about = "Aspen node daemon")]
struct Cli {
    /// Node data directory (bus store, config).
    #[arg(long, global = true, default_value_os_t = default_data_dir())]
    data_dir: PathBuf,
    #[command(subcommand)]
    command: Command,
}

/// `ASPEN_DATA` when set (a workspace's volume, w-354a), else `~/.aspen`.
pub(crate) fn default_data_dir() -> PathBuf {
    match std::env::var_os("ASPEN_DATA").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => dirs_home().join(".aspen"),
    }
}

pub(crate) fn dirs_home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[derive(Subcommand)]
enum Command {
    /// Run the node: API + web console on localhost.
    Up {
        /// Listen address for the API and console. Default 127.0.0.1:7420;
        /// headless nodes default to an ephemeral port (port 0 = let the OS
        /// pick — the actual address lands in daemon.json for status/CLI).
        #[arg(long)]
        listen: Option<std::net::SocketAddr>,
        /// Serve https on a separate port instead of the main one, e.g.
        /// 0.0.0.0:7443 (docs/TLS.md). Default: https shares --listen.
        #[arg(long)]
        tls_listen: Option<std::net::SocketAddr>,
        /// Directory with the built SPA (defaults to ui/dist next to the
        /// binary's source tree, if present).
        #[arg(long)]
        ui: Option<PathBuf>,
        /// Run detached in the background; logs to <data-dir>/aspen.log.
        #[arg(short = 'd', long)]
        detach: bool,
        /// Skip auto-reviving the sessions that were live at last shutdown.
        #[arg(long)]
        no_resume: bool,
        /// API only — don't serve the console (e.g. a second node on the
        /// same machine where one console is enough).
        #[arg(long)]
        headless: bool,
        /// Force the console on, overriding a headless default from config.
        #[arg(long, conflicts_with = "headless")]
        no_headless: bool,
    },
    /// Run a command (the node) with its database restored from Litestream's
    /// copy first and copied away while it runs, as the copy's only writer
    /// (docs/SERVICING.md). For containers.
    Litestream {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    /// Stop a detached node started with `up -d`. Agents under an agent
    /// host keep running, and the next `up` takes them back.
    Down {
        /// Stop the node's agents too (they resume at the next `up`).
        #[arg(long)]
        stop_agents: bool,
    },
    /// Restart the daemon in the same mode and port it's running in.
    Restart,
    /// Show node status: daemon, sessions, mesh.
    Status,
    /// Back up this node to a folder: its keys, agents, transcripts, and
    /// projects, sealed with a recovery key that you keep.
    Backup {
        /// A folder, such as an external disk, or s3://bucket/folder or
        /// azure://account/container/folder with the storage's keys in the
        /// environment. Each node has its own folder in it. Remembered for
        /// the next time.
        #[arg(long)]
        to: Option<PathBuf>,
        /// Make a new recovery key for the backups from now on. The earlier
        /// ones still need the key they were made with.
        #[arg(long)]
        new_key: bool,
        /// Include a repository's uncommitted and unpushed work from now on.
        /// This can bring in files with passwords, such as .env.
        #[arg(long, value_name = "FOLDER")]
        include_work: Vec<PathBuf>,
        /// Stop including a repository's work.
        #[arg(long, value_name = "FOLDER")]
        leave_out_work: Vec<PathBuf>,
        /// List the backups in the folder, and make none.
        #[arg(long)]
        list: bool,
        /// Back up every machine of yours in the mesh. The node must be
        /// running, and each machine set up (Settings, Backup).
        #[arg(long, conflicts_with_all = ["to", "new_key", "list", "include_work", "leave_out_work"])]
        all: bool,
    },
    /// Bring a node back from its backup, on a new or wiped machine.
    Restore {
        /// The backup folder, or one node's folder in it. It can be
        /// s3://bucket/folder or azure://account/container/folder.
        from: PathBuf,
        /// Which node, when the folder has several.
        #[arg(long)]
        node: Option<String>,
        /// Which backup. The newest one, unless you say.
        #[arg(long)]
        backup: Option<String>,
        /// Where a folder of the old machine is on this one, as OLD=NEW.
        #[arg(long, value_name = "OLD=NEW")]
        moved: Vec<String>,
        /// The old machine was stolen: make new keys, so the mesh can stop
        /// trusting the old ones.
        #[arg(long)]
        new_keys: bool,
        /// Show the plan, and change nothing.
        #[arg(long)]
        dry_run: bool,
        /// Don't ask before restoring.
        #[arg(short, long)]
        yes: bool,
        /// Read the recovery key from this environment variable.
        #[arg(long, value_name = "NAME")]
        key_env: Option<String>,
    },
    /// Start the daemon at login, as you (a systemd --user unit, a
    /// LaunchAgent, or a Scheduled Task) — never a system service.
    Autostart {
        #[command(subcommand)]
        command: AutostartCommand,
    },
    /// Get or set daemon start defaults (headless, listen), harness args,
    /// and the update policy.
    Config {
        /// Setting name: headless | listen | topology | claude-args |
        /// advertise | console-origins | owner-name | update | update-window | update-soak |
        /// update-skip | update-check.
        /// Omit to list all.
        key: Option<String>,
        /// New value. Omit to show the current value; "-" clears it.
        value: Option<String>,
    },
    /// Update aspen in place from the latest release (or a given version).
    Update {
        /// Install a specific version (tag), e.g. v0.2.0. Default: latest.
        #[arg(long)]
        version: Option<String>,
        /// Reinstall even if the version matches.
        #[arg(long)]
        force: bool,
        /// Restart a running daemon on the new binary after updating
        /// (sessions are revived automatically on startup). The new daemon
        /// is health-checked; if it doesn't come up, the previous binary is
        /// put back.
        #[arg(long)]
        restart: bool,
        /// Only report what the release channel has; change nothing.
        #[arg(long, conflicts_with_all = ["force", "restart", "rollback"])]
        check: bool,
        /// Put the previous binary back (the rollback slot kept by the last
        /// update) and restart a running daemon onto it.
        #[arg(long, conflicts_with_all = ["force", "version"])]
        rollback: bool,
        /// Launched by the daemon (policy or an operator's request); no
        /// behavior change beyond labeling the outcome.
        #[arg(long, hide = true)]
        unattended: bool,
        /// Who asked (policy | operator | peer:<node>), for the outcome.
        #[arg(long, hide = true, default_value = "cli")]
        trigger: String,
    },
    /// Claude Code hook relay (installed by `aspen hooks install`): reads the
    /// hook's JSON on stdin and nudges the local daemon. Always exits 0.
    #[command(hide = true)]
    Hook,
    /// The tool bridge for harnesses that reach tools through a stdio MCP
    /// server (Codex): serves the bus tools over stdin/stdout and forwards
    /// each call to the node named by ASPEN_NODE_API (HARNESSES.md).
    #[command(hide = true)]
    Mcp,
    /// The agent host (PROPOSALS-2026-12-A): holds one agent's pipes so the
    /// agent outlives its node. Started by the node, never by hand.
    #[command(hide = true)]
    Host,
    /// Starts a detached node again when it stops unexpectedly (keeper.rs).
    /// Started by `up -d`, never by hand.
    #[command(hide = true)]
    Keep,
    /// Claude Code hooks that let Aspen notice sessions started, resumed, or
    /// forked outside it (SessionStart/SessionEnd → the local daemon).
    Hooks {
        #[command(subcommand)]
        command: HooksCommand,
        /// Which harness's hooks: `claude` (~/.claude/settings.json) or
        /// `codex` (~/.codex/hooks.json). The payload and the relay are the same.
        #[arg(long, global = true, default_value = "claude")]
        harness: String,
    },
    /// Tail the daemon log (<data-dir>/aspen.log).
    Logs {
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
    },
    /// Developer harness commands against a live agent runtime.
    Dev {
        #[command(subcommand)]
        command: DevCommand,
    },
    /// Bus inspection.
    Bus {
        #[command(subcommand)]
        command: BusCommand,
    },
    /// Repo registry operations.
    Repos {
        #[command(subcommand)]
        command: ReposCommand,
    },
    /// Join an organization through its controller: prints an address, a
    /// code, and this machine's key for a person to approve in a browser,
    /// then joins as one more mesh membership with policy roles. Run it
    /// again when the node shows "needs sign-in".
    Login {
        /// The controller's address, for example https://grove.example.com.
        url: String,
        /// This node's name, before it joins its first mesh (defaults to
        /// the hostname). A node has one name in every mesh.
        #[arg(long)]
        node: Option<String>,
        /// Don't open the approval page in a browser.
        #[arg(long)]
        no_browser: bool,
        /// Join as a machine of the organization's, with no person:
        /// `project-home`. Only an administrator can approve it, and the
        /// node then runs no agents.
        #[arg(long, value_parser = ["project-home"])]
        service: Option<String>,
        /// Accept the organization's terms without the question, for a
        /// script: the version you read.
        #[arg(long, value_name = "VERSION")]
        accept_terms: Option<u64>,
    },
    /// What each organization may ask of this machine, and what you
    /// accepted; `accept <org>` accepts new terms.
    Terms {
        #[command(subcommand)]
        command: Option<TermsCommand>,
    },
    /// Write a report of how Aspen behaved on this machine, to read and
    /// attach to an issue. Nothing is sent.
    Report {
        /// How many weeks, this one included.
        #[arg(long, default_value_t = 4)]
        weeks: usize,
        /// Where to write it; `-` prints it. Default: a new file in this
        /// folder.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// Mesh membership: identity, certification, peers.
    Mesh {
        #[command(subcommand)]
        command: MeshCommand,
    },
    /// People on this mesh (run where the root key lives).
    People {
        #[command(subcommand)]
        command: PeopleCommand,
    },
    /// Who may do what on each project (run where the root key lives):
    /// `set <project> <person> <role>`, `home <project> <node>`, and
    /// `show <project>`.
    Roles {
        #[command(subcommand)]
        command: RolesCommand,
    },
    /// Every console certified on this mesh, its person, and when it last
    /// connected; `remove <name>` revokes one (run where the root key lives).
    Consoles {
        #[command(subcommand)]
        command: Option<ConsolesCommand>,
    },
    /// TLS: the mesh certificate authority, this node's certificate, and
    /// trusting the mesh CA on this computer (docs/TLS.md).
    Tls {
        #[command(subcommand)]
        command: TlsCommand,
    },
    /// Move a session to another node: it stops here and resumes there
    /// with its context (PROPOSALS-2026-09 §5). `--copy` forks it there
    /// instead and leaves this one running.
    Move {
        /// Agent name (`main@repo`, or `main@repo@node` for a remote one)
        agent: String,
        /// Target node name. Leave it out, with --repo, to move the agent to
        /// another repo on its own node, history kept as it was.
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        copy: bool,
        /// For a repo move (no --to): start the agent in the other repo
        /// without its memory (it's carried by default)
        #[arg(long)]
        no_memory: bool,
        /// Repo path on the target (default: the counterpart by git origin, else basename)
        #[arg(long)]
        repo: Option<String>,
        /// Bare name on the target (default: the same)
        #[arg(long)]
        r#as: Option<String>,
        /// Also carry uncommitted changes as a patch and apply them there
        #[arg(long)]
        with_changes: bool,
    },
    /// Move every live session off a node (before servicing it)
    Evacuate {
        /// The node to empty (default: this one)
        node: Option<String>,
        /// Where its sessions go
        #[arg(long)]
        to: String,
    },
    /// Session bundles as files: export one, import one.
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
}

#[derive(Subcommand)]
enum SessionCommand {
    /// Write a `.aspen-session` bundle (transcript, its tool results and
    /// subagents, project memory, session-written artifacts)
    Export {
        agent: String,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Install a bundle here and register its agent (not started)
    Import {
        file: PathBuf,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        r#as: Option<String>,
    },
    /// Start a session from a template (PLUGINS.md §templates)
    New {
        /// Template name or id
        #[arg(long)]
        template: String,
        /// Bare name for the new agent (default: the template's)
        #[arg(long)]
        name: Option<String>,
        /// Repo path, handle, or basename (default: the template's)
        #[arg(long)]
        repo: Option<String>,
        /// Start it on this peer instead of here
        #[arg(long)]
        node: Option<String>,
        /// The repo's autorun surface has been reviewed
        #[arg(long)]
        trust: bool,
    },
}

#[derive(Subcommand)]
enum HooksCommand {
    /// Add the SessionStart/SessionEnd hooks to ~/.claude/settings.json.
    Install,
    /// Remove them.
    Uninstall,
    /// Show whether they are installed.
    Status,
}

#[derive(Subcommand)]
enum AutostartCommand {
    /// Install the unit and bring the daemon under it (a daemon started by
    /// hand is stopped and started again supervised; sessions are revived).
    Enable {
        /// Install only; leave whatever is running alone.
        #[arg(long)]
        no_start: bool,
    },
    /// Remove the unit. Stops nothing that is running.
    Disable,
    /// Is it installed, and is the running daemon under it?
    Status,
}

#[derive(Subcommand)]
enum ReposCommand {
    /// Find repos from Claude Code's session store (~/.claude/projects)
    /// and add them to this node's registry.
    Discover,
    /// Write a repo *with its context* to one file (docs/BUNDLES.md): the
    /// working tree, every session (paths made portable), memory, names.
    Export {
        /// The repo directory.
        path: PathBuf,
        /// Output file or directory (default: <data-dir>/exports/<repo>-<stamp>.aspen-repo).
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// tracked (git files + .git, default) | untracked (+ new files, honoring
        /// .gitignore) | all (everything, dotfiles and ignored files) | none (context only)
        #[arg(long, default_value = "tracked")]
        repo: String,
        /// Only these session ids (comma-separated); default: all.
        #[arg(long)]
        sessions: Option<String>,
        /// Leave out the sidecar folders (tool results, subagent and workflow transcripts).
        #[arg(long)]
        no_sidecars: bool,
        #[arg(long)]
        no_memory: bool,
        /// Leave out the Aspen names, charters, bookmarks and lineage.
        #[arg(long)]
        no_names: bool,
        /// Seal the file with a passphrase (asked for twice).
        #[arg(long)]
        seal: bool,
        /// Read the passphrase from this environment variable instead of asking.
        #[arg(long)]
        passphrase_env: Option<String>,
    },
    /// Import a repo bundle: a new repo at --to, or on top of one there.
    Import {
        file: PathBuf,
        /// Where the repo goes (new: absent or empty; --top-up: an existing repo).
        #[arg(long)]
        to: PathBuf,
        /// Merge into the repo at --to instead of creating it.
        #[arg(long)]
        top_up: bool,
        /// With --top-up: also write the bundle's repo files this repo lacks.
        #[arg(long)]
        missing_files: bool,
        /// Do not register the bundle's names.
        #[arg(long)]
        no_names: bool,
        /// Show the plan and stop.
        #[arg(long)]
        dry_run: bool,
        #[arg(short = 'y', long)]
        yes: bool,
        #[arg(long)]
        passphrase_env: Option<String>,
    },
}

#[derive(Subcommand)]
enum TlsCommand {
    /// The CA as known here, this node's certificate and the names it
    /// covers, and the last renewal outcome.
    Status,
    /// Where the root key lives: create the mesh CA (or show it).
    Ca {
        /// Constrain DNS names to these suffixes (only at creation), e.g.
        /// --dns-suffix .local --dns-suffix .example.ts.net. Default: DNS
        /// unconstrained; addresses are always constrained to private space.
        #[arg(long)]
        dns_suffix: Vec<String>,
        /// Mint a new CA (every leaf is re-issued, every computer must
        /// trust the new one).
        #[arg(long)]
        rotate: bool,
    },
    /// Put the mesh CA into this computer's trust stores (Windows user
    /// roots, macOS login keychain, Chrome's NSS database, Firefox
    /// profiles), behind each platform's own prompt; prints what needs a
    /// terminal (Linux system anchors) instead of escalating.
    Trust {
        /// Only report which stores hold the CA.
        #[arg(long)]
        check: bool,
        /// Take the CA out of the stores instead.
        #[arg(long)]
        remove: bool,
        /// Print the CA PEM (for a store handled by hand) and stop.
        #[arg(long)]
        print: bool,
        /// Also the Linux system anchors, through sudo.
        #[arg(long)]
        system: bool,
        /// Do not ask before writing.
        #[arg(short = 'y', long)]
        yes: bool,
    },
    /// Ask the running daemon to request (or mint, on the root) a
    /// certificate now.
    Renew,
    /// Offline path, on a node whose root is not linked: print a request
    /// blob for `aspen tls sign` where the root key lives.
    Request,
    /// Where the root key lives: sign a request blob into a bundle for
    /// `aspen tls install` on the requesting node.
    Sign { blob: String },
    /// On the requesting node: install a signed bundle.
    Install { blob: String },
}

#[derive(Subcommand)]
enum PeopleCommand {
    /// Add a person: prints their id and handle. Refused while any node
    /// runs a version without Part 2.
    Add { name: String },
    /// List the people.
    List,
    /// Remove a person and revoke every certificate they hold.
    Remove { handle: String },
}

#[derive(Subcommand)]
enum RolesCommand {
    /// Give a person a role on a project: owner, builder, or observer;
    /// `none` takes the role away. Signs the project's new role list.
    Set {
        /// The project's name or id.
        project: String,
        /// The person's handle, such as `ana`.
        person: String,
        role: String,
    },
    /// A project's members and roles, from its role list; every project
    /// with a list when no project is given.
    Show { project: Option<String> },
    /// Name a node the project's home: it keeps a copy of every member's
    /// agent transcripts on the project, readable by each one's person.
    /// `--off` stops it.
    Home {
        /// The project's name or id.
        project: String,
        /// The node's name.
        node: String,
        #[arg(long)]
        off: bool,
    },
}

#[derive(Subcommand)]
enum TermsCommand {
    /// Read an organization's new terms and accept them for this machine.
    Accept {
        /// The organization, as `aspen terms` names it.
        org: String,
        /// Accept without the question, for a script: the version you read.
        #[arg(long, value_name = "VERSION")]
        serial: Option<u64>,
    },
}

#[derive(Subcommand)]
enum ConsolesCommand {
    /// Revoke a console: every node drops it within 60 seconds.
    Remove { name: String },
}

#[derive(Subcommand)]
enum MeshCommand {
    /// Create a new mesh here: root key + this node's certified identity.
    Init {
        /// Mesh name.
        #[arg(long)]
        mesh: String,
        /// This node's name (defaults to hostname).
        #[arg(long)]
        node: Option<String>,
    },
    /// On a new node: generate identity, print the enroll blob for the
    /// root holder.
    Enroll {
        #[arg(long)]
        node: Option<String>,
    },
    /// Where the root key lives: turn an enroll blob into a join bundle
    /// (the cert plus this node's cert/URL/relay so `join` wires the link).
    Certify {
        blob: String,
        /// On an upgraded mesh: whose it is, by handle (`ana`). Default:
        /// you, the owner. Another person's node may write only what their roles allow (`aspen roles set`).
        #[arg(long)]
        person: Option<String>,
        /// On an upgraded mesh: node | console. Default: console for a
        /// `console-` name, else node.
        #[arg(long)]
        kind: Option<String>,
        /// It has the name of a node that's in the mesh, and new keys: its
        /// old machine is lost or stolen. The mesh stops trusting the old
        /// keys.
        #[arg(long, conflicts_with = "kind")]
        replace: bool,
        /// How the joining node reaches THIS node, e.g.
        /// ws://host:7420/api/federation/ws. Omit if this node will dial
        /// the joiner instead (then add it with `peers-add --url` here).
        #[arg(long)]
        url: Option<String>,
    },
    /// On the new node: install a join bundle (or bare cert blob).
    Join {
        blob: String,
        /// For a second mesh: what its peers may do here (full | observe)
        #[arg(long)]
        policy: Option<String>,
    },
    /// Tell the running daemon to re-read mesh files (done automatically
    /// after every mesh command; use this if the daemon was down then).
    Reload,
    /// Execute the mesh changes the console queued (mesh-pending.json),
    /// reviewing each one. This is the shell-side half of the ceremony:
    /// the console authors, a shell with the keys applies.
    Apply {
        /// Apply everything without asking.
        #[arg(long, short = 'y')]
        yes: bool,
    },
    /// Print this node's cert blob (give it to peers via `peers add`).
    Export,
    /// Register a peer's cert blob, optionally with a dial URL.
    PeersAdd {
        blob: String,
        /// ws://host:port/api/federation/ws — omit if the peer dials us.
        #[arg(long)]
        url: Option<String>,
    },
    /// Forget a peer here: stop dialing it. Its certificate still stands,
    /// so it can link again. To stop trusting it on every node, use
    /// `aspen consoles remove` for a console or `aspen people remove` for
    /// a person.
    PeersRemove { node: String },
    /// Once, where the root key lives: make you the owner, re-issue this
    /// node's certificate as version 2 (the others renew to it), and set
    /// the policy to roles (PROPOSALS-2026-12-I Part 2).
    Upgrade {
        /// Your name as people see it. Default: `aspen config owner-name`,
        /// else git's user.name.
        #[arg(long)]
        name: Option<String>,
        /// Later, once every node and console holds version 2: refuse
        /// version 1 certificates everywhere.
        #[arg(long)]
        require_v2: bool,
    },
    /// Leave the mesh: drop membership and this node's cert; keep the
    /// keypair for a future enroll.
    Leave {
        /// This node holds the root key: delete it too, ending the mesh.
        #[arg(long)]
        discard_root: bool,
        /// Leave an additional mesh by name (the primary needs no --mesh)
        #[arg(long)]
        mesh: Option<String>,
    },
    /// What peers of a mesh may do on this node: full | observe
    Policy { mesh: String, policy: String },
    /// Print this mesh's ROOT PUBLIC key (safe to give a relay).
    RootPubkey,
    /// Rendezvous relays this node sits on: add one, remove one, or clear
    /// all. Every node hosts one at ws://<host>:<port>/api/federation/relay.
    Relay {
        /// wss://host/relay — omit to clear all.
        url: Option<String>,
        /// Remove this URL instead of adding it.
        #[arg(long)]
        remove: bool,
        /// Make this URL the preferred relay (first in the list): a peer
        /// present on several is linked through it, mail goes to it.
        #[arg(long, conflicts_with = "remove")]
        first: bool,
    },
    /// Show mesh membership as configured on disk.
    Status,
}

#[derive(Subcommand)]
enum DevCommand {
    /// Spawn one agent, send one prompt, stream the turn, shut down.
    Oneshot {
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        prompt: String,
        #[arg(long)]
        allow_all: bool,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        resume: Option<String>,
        /// Agent name on the bus.
        #[arg(long, default_value = "dev")]
        name: String,
    },
    /// Interactive chat with a spawned agent (terminal REPL).
    Chat {
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        allow_all: bool,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        resume: Option<String>,
        #[arg(long, default_value = "dev")]
        name: String,
    },
    /// Two agents in one repo talking over the bus — the P0 proof.
    Duo {
        #[arg(long)]
        repo: PathBuf,
        #[arg(long)]
        model: Option<String>,
        /// Seconds to wait for the round trip before giving up.
        #[arg(long, default_value_t = 240)]
        timeout: u64,
    },
    /// A stand-in runtime for the agent host's tests: echoes lines, asks
    /// Claude-style control requests, writes later, exits on request.
    #[command(hide = true)]
    FakeRuntime,
}

#[derive(Subcommand)]
enum BusCommand {
    /// The lookback: chronology, delivery state, ingestion acks.
    Log {
        #[arg(short = 'n', long, default_value_t = 30)]
        lines: i64,
    },
}

fn main() -> Result<()> {
    // The agent host (PROPOSALS-2026-12-A) runs on its own small runtime,
    // and a closed pipe or socket must never kill it: the agent it holds
    // would go with it.
    if std::env::args().nth(1).as_deref() == Some("host") {
        #[cfg(unix)]
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }
        return tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(aspen_core::host::serve());
    }
    // While this is the only thread.
    aspen_node::datadir::listen();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(cli_main())
}

async fn cli_main() -> Result<()> {
    // Die quietly when a pipe closes (`aspen status | head`), like other
    // unix CLIs, instead of panicking on the failed println.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "aspen=info,aspen_claude=info,aspen_node=info".into()),
        )
        .with_writer(std::io::stderr)
        // Detached daemons log to a file: no color codes there.
        // No colour into a file: detached (aspen.log) or under a supervisor
        // (the unit appends to the same file).
        .with_ansi(
            std::env::var_os("ASPEN_DETACHED").is_none()
                && std::env::var_os("ASPEN_SUPERVISOR").is_none(),
        )
        .init();

    let _ = aspen_node::federation::VERSION.set((
        env!("CARGO_PKG_VERSION").to_owned(),
        env!("ASPEN_GIT_SHA").to_owned(),
    ));
    let cli = Cli::parse();
    match cli.command {
        Command::Up {
            listen,
            tls_listen,
            ui,
            detach,
            no_resume,
            headless,
            no_headless,
        } => {
            let cfg = aspen_node::settings::load(&cli.data_dir).daemon;
            // headless: explicit flags win, else the configured default.
            let headless = if headless {
                true
            } else if no_headless {
                false
            } else {
                cfg.headless.unwrap_or(false)
            };
            // listen: --listen wins, else config, else the built-in default.
            // Headless nodes take an ephemeral port (the fixed port exists
            // for the console; WSL2 forwards Linux listeners onto Windows
            // localhost, so fixed ports collide across the sides).
            let listen = listen
                .or_else(|| cfg.listen.as_deref().and_then(|s| s.parse().ok()))
                .unwrap_or_else(|| {
                    let port = if headless { 0 } else { 7420 };
                    std::net::SocketAddr::from(([127, 0, 0, 1], port))
                });
            let tls_listen =
                tls_listen.or_else(|| cfg.tls_listen.as_deref().and_then(|s| s.parse().ok()));
            // Detached start: re-exec self in a new session, redirect output
            // to a log file, record the pid, and return.
            if detach && std::env::var_os("ASPEN_DETACHED").is_none() {
                return spawn_detached(
                    &cli.data_dir,
                    listen,
                    tls_listen,
                    ui.as_deref(),
                    no_resume,
                    headless,
                );
            }
            // Before anything in the folder is touched: another node may run
            // on it, with its agents.
            let one_node = onenode::hold(&cli.data_dir)?;
            // Files that side copies of a node that stopped suddenly left.
            aspen_node::sidecopy::clean(&cli.data_dir);
            // In an organization's workspace, the container's environment
            // carries a one-time token: enroll with it before the node opens
            // (w-354a). A node that already belongs leaves it unused.
            if let Some(env) = aspen_node::workspace::Env::from_env() {
                let files = aspen_node::mesh::MeshFiles::new(&cli.data_dir);
                let done = tokio::task::spawn_blocking(move || {
                    aspen_node::workspace::enroll_if_needed(&files, &env)
                })
                .await??;
                if let Some(summary) = done {
                    eprintln!("[aspen] workspace: {summary}");
                }
            }
            let node = Node::open(&cli.data_dir)?;
            // Windows Firewall probe (PowerShell, seconds): start it now so
            // the answer is in before the console asks, off the runtime.
            aspen_node::winfw::warm();
            if let Some(d) = &ui {
                eprintln!("[aspen] serving console from {}", d.display());
            }
            // Measurements, before the agents that come back are counted.
            aspen_node::measure::on_start(&node.inner);
            aspen_node::measure::spawn_loop(node.inner.clone());
            // The versions running agents started with, before they are
            // taken back (runtimes.rs).
            aspen_node::runtimes::load_kept(&node.inner);
            // Agents that kept running under their hosts while no node
            // was here: take them back before resuming anything
            // (PROPOSALS-2026-12-A §H-2).
            for name in node.attach_hosts().await {
                eprintln!("[aspen] took back @{name} from its host");
            }
            if !no_resume {
                let moved = aspen_node::forget::finish_old_moves(&node.inner);
                if moved > 0 {
                    tracing::info!(
                        agents = moved,
                        "finished moves an earlier version left half done"
                    );
                }
                aspen_node::asking::tidy(&node.inner);
                aspen_node::code::tidy(&node.inner);
                auto_revive(&cli.data_dir, node.clone());
                aspen_node::plugins::spawn_sync_timer(node.inner.clone());
                aspen_node::replicate::spawn_replicator(node.inner.clone());
            }
            // Servicing: report the last updater's outcome, start the
            // release check + drain loops.
            aspen_node::servicing::on_start(&node.inner);
            aspen_node::servicing::spawn_loops(node.inner.clone());
            // Keep aspen.log from growing without end.
            aspen_node::servicing::spawn_log_trim(node.inner.clone());
            // Every night's backup, once a folder is set (docs/BACKUP.md).
            aspen_node::backup_run::spawn_loop(node.inner.clone());
            // Projects that join an organization, from where it was (docs/JOIN.md).
            aspen_node::joinrun::spawn_loop(node.inner.clone());
            // Speech to text, where it is on: the model, and its worker.
            aspen_node::speech::spawn_loop(node.inner.clone(), env!("ASPEN_TARGET"));
            // The machine's CPU, load and memory, for the Mesh page's
            // Machines view; the roster sends the newest (hoststats.rs).
            aspen_node::hoststats::spawn_sampler(node.inner.clone());
            // Whether the data folder takes writes (datadir.rs).
            aspen_node::datadir::spawn_loop(node.inner.clone());
            // Model sign-ins, checked on a timer (PROPOSALS-2026-12-I §I2).
            aspen_node::signin::spawn_loop(node.inner.clone());
            // Turn costs recorded wrongly before v0.76, and each session's
            // usage read ahead of the page (turn_cost.rs).
            aspen_node::turn_cost::spawn_loop(node.inner.clone());
            // Runtime versions, and an update a restart cut off
            // (PROPOSALS-2026-12-M).
            aspen_node::runtimes::spawn_loop(node.inner.clone());
            aspen_node::setup::fill(&node.inner);
            // Adoption: notice forks/resumes of our agents' sessions made
            // outside Aspen (docs/SERVICING.md-adjacent; see adoption.rs).
            aspen_node::adoption::spawn_scanner(node.inner.clone(), 15);
            // The watchdog: tells the operator of quiet agents, long tool
            // calls, retries and projects gone quiet (PROPOSALS-2026-12-G §G3).
            aspen_node::watchdog::spawn_loop(node.inner.clone());
            // Commands that end while their agent is idle.
            aspen_node::node::spawn_activity_loop(node.inner.clone());
            // The search index (PROPOSALS-2026-12-I §I1): built in the
            // background, then kept up as things change.
            aspen_node::index::spawn_loop(node.inner.clone());
            // TLS: keep a leaf from the mesh root while a listener is
            // beyond loopback (docs/TLS.md).
            aspen_node::tls::spawn_loop(node.inner.clone());
            // Project files: fetch, write and watch each member project's
            // folder; keep the repo links (PROPOSALS-2026-11-A §5).
            aspen_node::projfiles::spawn_loop(node.inner.clone());
            // Boards name this node's agents by their full address
            // (PROPOSALS-2026-11-E), once the mesh is up.
            {
                let inner = node.inner.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                    let n = tokio::task::spawn_blocking(move || {
                        let n = aspen_node::boards::qualify_local_members(&inner);
                        if n > 0 {
                            aspen_node::federation::broadcast_roster(&inner);
                        }
                        n
                    })
                    .await
                    .unwrap_or(0);
                    if n > 0 {
                        tracing::info!(projects = n, "board members recorded by full address");
                    }
                });
            }
            // daemon.json is written by serve() once the port is bound and
            // removed here only if it is still ours — a failed bind must not
            // clobber a healthy daemon's state file.
            let result = api::serve(node, listen, tls_listen, ui, headless, &cli.data_dir).await;
            let ours = read_daemon_state(&cli.data_dir)
                .and_then(|s| s.get("pid").and_then(|p| p.as_u64()))
                == Some(std::process::id() as u64);
            if ours {
                remove_daemon_state(&cli.data_dir);
            }
            // The next node may start, even if this process takes a moment
            // more to end.
            drop(one_node);
            result
        }
        Command::Down { stop_agents } => {
            if stop_agents {
                let _ = std::fs::write(aspen_node::node::stop_agents_flag(&cli.data_dir), b"1");
            }
            stop_detached(&cli.data_dir)?;
            let kept = hosted_agents(&cli.data_dir);
            if !stop_agents && !kept.is_empty() {
                println!(
                    "{} agent{} keep running without a node: {}. The next `aspen up` takes them back. To stop them too, run `aspen down --stop-agents`.",
                    kept.len(),
                    if kept.len() == 1 { "" } else { "s" },
                    kept.join(", ")
                );
            }
            Ok(())
        }
        Command::Restart => restart_daemon(&cli.data_dir),
        Command::Keep => keeper::run(&cli.data_dir),
        #[cfg(not(unix))]
        Command::Litestream { .. } => anyhow::bail!("aspen litestream runs on Linux and macOS"),
        #[cfg(unix)]
        Command::Litestream { command } => match litestream::run(&cli.data_dir, command).await {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("aspen-litestream: {e:#}");
                std::process::exit(1);
            }
        },
        Command::Config { key, value } => config_command(&cli.data_dir, key, value),
        Command::Status => status::run(&cli.data_dir),
        Command::Backup {
            to,
            new_key,
            include_work,
            leave_out_work,
            list,
            all,
        } if !all => backup::backup(
            &cli.data_dir,
            backup::Ask {
                to,
                new_key,
                include_work,
                leave_out_work,
                list,
            },
        ),
        Command::Backup { .. } => backup::every(&cli.data_dir),
        Command::Restore {
            from,
            node,
            backup,
            moved,
            new_keys,
            dry_run,
            yes,
            key_env,
        } => {
            backup::restore(
                &cli.data_dir,
                &from,
                backup::Which {
                    node,
                    backup,
                    moved,
                    new_keys,
                    dry_run,
                    yes,
                    key_env,
                },
            )
            .await
        }
        Command::Autostart { command } => {
            let st = match command {
                AutostartCommand::Enable { no_start } => {
                    autostart::enable(&cli.data_dir, !no_start)?
                }
                AutostartCommand::Disable => autostart::disable(&cli.data_dir)?,
                AutostartCommand::Status => autostart::status(&cli.data_dir),
            };
            print_autostart(&st);
            Ok(())
        }
        Command::Repos { command } => match command {
            ReposCommand::Discover => {
                let node = Node::open(&cli.data_dir)?;
                let found = node.discover_repos()?;
                if found.is_empty() {
                    println!("no repos found under ~/.claude/projects");
                }
                for (path, sessions, added) in found {
                    println!(
                        "{} {}  ({} session{})",
                        if added { "added " } else { "known " },
                        path.display(),
                        sessions,
                        if sessions == 1 { "" } else { "s" },
                    );
                }
                Ok(())
            }
            ReposCommand::Export {
                path,
                out,
                repo,
                sessions,
                no_sidecars,
                no_memory,
                no_names,
                seal,
                passphrase_env,
            } => {
                let abs = |p: &std::path::Path| {
                    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
                };
                let passphrase = if let Some(var) = passphrase_env {
                    Some(std::env::var(&var).map_err(|_| anyhow::anyhow!("${var} is not set"))?)
                } else if seal {
                    let a = rpassword::prompt_password("passphrase: ")?;
                    let b = rpassword::prompt_password("again: ")?;
                    if a != b {
                        anyhow::bail!("the passphrases differ");
                    }
                    if a.is_empty() {
                        anyhow::bail!("an empty passphrase seals nothing");
                    }
                    Some(a)
                } else {
                    None
                };
                println!("exporting {} …", abs(&path).display());
                let v = local_api_post(
                    &cli.data_dir,
                    "/api/repos/export",
                    serde_json::json!({
                        "path": abs(&path),
                        "out": out.as_deref().map(abs),
                        "repo_mode": repo,
                        "sessions": sessions.map(|s| s.split(',').map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect::<Vec<_>>()),
                        "sidecars": !no_sidecars,
                        "memory": !no_memory,
                        "names": !no_names,
                        "passphrase": passphrase,
                    }),
                    3600,
                )?;
                println!(
                    "wrote {} — {} files, {} session{}, {:.1} MB{}",
                    v["out"].as_str().unwrap_or("?"),
                    v["files"],
                    v["sessions"],
                    if v["sessions"].as_u64() == Some(1) {
                        ""
                    } else {
                        "s"
                    },
                    v["bytes"].as_f64().unwrap_or(0.0) / 1_048_576.0,
                    if v["sealed"].as_bool() == Some(true) {
                        ", sealed"
                    } else {
                        ""
                    }
                );
                for n in v["notes"].as_array().into_iter().flatten() {
                    println!("  note: {}", n.as_str().unwrap_or(""));
                }
                Ok(())
            }
            ReposCommand::Import {
                file,
                to,
                top_up,
                missing_files,
                no_names,
                dry_run,
                yes,
                passphrase_env,
            } => {
                let abs = |p: &std::path::Path| {
                    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
                };
                let file = abs(&file);
                let passphrase = if let Some(var) = passphrase_env {
                    Some(std::env::var(&var).map_err(|_| anyhow::anyhow!("${var} is not set"))?)
                } else if aspen_node::repobundle::is_sealed(&file)? {
                    Some(rpassword::prompt_password(
                        "this bundle is sealed — passphrase: ",
                    )?)
                } else {
                    None
                };
                let opts = serde_json::json!({
                    "file": file,
                    "passphrase": passphrase,
                    "target": abs(&to),
                    "mode": if top_up { "top_up" } else { "new" },
                    "repo_files": if missing_files { "missing" } else { "none" },
                    "names": !no_names,
                });
                println!("reading {} …", file.display());
                let plan = local_api_post(
                    &cli.data_dir,
                    "/api/repos/import/preflight",
                    opts.clone(),
                    3600,
                )?;
                print_bundle_plan(&plan);
                let blockers = plan["blockers"].as_array().cloned().unwrap_or_default();
                if !blockers.is_empty() {
                    anyhow::bail!(
                        "cannot import: {}",
                        blockers
                            .iter()
                            .filter_map(|b| b.as_str())
                            .collect::<Vec<_>>()
                            .join("; ")
                    );
                }
                if dry_run {
                    return Ok(());
                }
                if !yes {
                    print!("import? [y/N] ");
                    use std::io::Write as _;
                    std::io::stdout().flush().ok();
                    let mut line = String::new();
                    std::io::stdin().read_line(&mut line).ok();
                    if !matches!(line.trim(), "y" | "Y" | "yes") {
                        println!("left as is.");
                        return Ok(());
                    }
                }
                let mut body = opts;
                body["staging_id"] = plan["staging_id"].clone();
                let r = local_api_post(&cli.data_dir, "/api/repos/import", body, 3600)?;
                println!(
                    "imported into {} (#{})",
                    r["repo"].as_str().unwrap_or("?"),
                    r["handle"].as_str().unwrap_or("?")
                );
                let n = |k: &str| r[k].as_array().map(|a| a.len()).unwrap_or(0);
                println!(
                    "  repo files written {} · sessions installed {} · replaced {} · forked {} · kept {} · memory written {} · names {}",
                    r["repo_files_written"], n("sessions_installed"), n("sessions_replaced"), n("sessions_forked"), n("sessions_kept"), r["memory_written"], n("names")
                );
                for c in r["memory_conflicts"].as_array().into_iter().flatten() {
                    println!(
                        "  memory conflict kept beside: {}",
                        c.as_str().unwrap_or("")
                    );
                }
                if r["residue"].as_u64().unwrap_or(0) > 0 {
                    println!("  note: {} path(s) from the source machine could not be rewritten (advisory)", r["residue"]);
                }
                for x in r["notes"].as_array().into_iter().flatten() {
                    println!("  note: {}", x.as_str().unwrap_or(""));
                }
                println!("names are registered, not started — resume them from the console or `aspen resume`.");
                Ok(())
            }
        },
        Command::Update {
            version,
            force,
            restart,
            check,
            rollback,
            unattended,
            trigger,
        } => update::run(
            &cli.data_dir,
            update::Opts {
                version: version.as_deref(),
                force,
                restart,
                unattended,
                trigger: &trigger,
                rollback,
                check,
            },
        ),
        Command::Hook => hook_relay(&cli.data_dir),
        Command::Mcp => mcp_bridge(),
        Command::Host => aspen_core::host::serve().await,
        Command::Hooks { command, harness } => hooks_command(&cli.data_dir, command, &harness),
        Command::Logs { lines } => {
            for l in aspen_node::servicing::tail_log(&cli.data_dir, lines) {
                println!("{l}");
            }
            Ok(())
        }
        Command::Dev { command } => match command {
            DevCommand::FakeRuntime => fake_runtime(),
            DevCommand::Oneshot {
                repo,
                prompt,
                allow_all,
                model,
                resume,
                name,
            } => {
                let node = Node::open(&cli.data_dir)?;
                dev_oneshot(&node, name, repo, prompt, allow_all, model, resume).await
            }
            DevCommand::Chat {
                repo,
                allow_all,
                model,
                resume,
                name,
            } => {
                let node = Node::open(&cli.data_dir)?;
                dev_chat(&node, name, repo, allow_all, model, resume).await
            }
            DevCommand::Duo {
                repo,
                model,
                timeout,
            } => {
                let node = Node::open(&cli.data_dir)?;
                dev_duo(&node, repo, model, timeout).await
            }
        },
        Command::Bus { command } => match command {
            BusCommand::Log { lines } => bus_log(&cli.data_dir, lines),
        },
        Command::Login {
            url,
            node,
            no_browser,
            service,
            accept_terms,
        } => {
            let files = aspen_node::mesh::MeshFiles::new(&cli.data_dir);
            let summary = login::login(
                &files,
                &url,
                node,
                default_node_name,
                !no_browser,
                service.as_deref(),
                accept_terms,
            )?;
            println!("{summary}");
            notify_daemon_reload(&cli.data_dir);
            Ok(())
        }
        Command::Terms { command } => {
            let files = aspen_node::mesh::MeshFiles::new(&cli.data_dir);
            match command {
                None => terms::show(&files),
                Some(TermsCommand::Accept { org, serial }) => terms::accept(&files, &org, serial),
            }
        }
        Command::Report { weeks, out } => report_command(&cli.data_dir, weeks, out),
        Command::Mesh { command } => mesh_command(&cli.data_dir, command),
        Command::People { command } => people_command(&cli.data_dir, command),
        Command::Roles { command } => roles_command(&cli.data_dir, command),
        Command::Consoles { command } => consoles_command(&cli.data_dir, command),
        Command::Tls { command } => tls_command(&cli.data_dir, command),
        Command::Move {
            agent,
            to,
            copy,
            repo,
            r#as,
            with_changes,
            no_memory,
        } => {
            let Some(to) = to else {
                let Some(repo) = repo else {
                    anyhow::bail!("give --to <node>, or --repo <path> to move the agent to another repo on its node");
                };
                if copy || with_changes {
                    anyhow::bail!("--copy and --with-changes go with --to; a repo move leaves changes where they are");
                }
                let v = local_api_post(
                    &cli.data_dir,
                    &format!("/api/agents/{}/move-repo", urlencoding::encode(&agent)),
                    serde_json::json!({ "repo": repo, "name": r#as, "memory": !no_memory }),
                    600,
                )?;
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(());
            };
            let v = local_api_post(
                &cli.data_dir,
                &format!("/api/agents/{}/move", urlencoding::encode(&agent)),
                serde_json::json!({ "to": to, "mode": if copy { "copy" } else { "move" }, "repo": repo, "name": r#as, "apply_patch": with_changes }),
                600,
            )?;
            println!("{}", serde_json::to_string_pretty(&v)?);
            Ok(())
        }
        Command::Evacuate { node, to } => {
            let node = match node {
                Some(n) => n,
                None => {
                    let files = aspen_node::mesh::MeshFiles {
                        data_dir: cli.data_dir.clone(),
                    };
                    files
                        .load_identity()
                        .ok()
                        .flatten()
                        .map(|i| i.node)
                        .unwrap_or_else(|| "local".into())
                }
            };
            let v = local_api_post(
                &cli.data_dir,
                &format!("/api/mesh/{}/evacuate", urlencoding::encode(&node)),
                serde_json::json!({ "to": to }),
                60,
            )?;
            println!("{}", serde_json::to_string_pretty(&v)?);
            println!("watch progress with `aspen status` or the Mesh panel; cancel with the update cancel (DELETE /api/update).");
            Ok(())
        }
        Command::Session { command } => match command {
            SessionCommand::Export { agent, out } => {
                let out = std::path::absolute(&out).unwrap_or(out);
                let v = local_api_post(
                    &cli.data_dir,
                    &format!("/api/agents/{}/export", urlencoding::encode(&agent)),
                    serde_json::json!({ "out": out.to_string_lossy() }),
                    300,
                )?;
                println!("{}", serde_json::to_string_pretty(&v)?);
                Ok(())
            }
            SessionCommand::New {
                template,
                name,
                repo,
                node,
                trust,
            } => {
                let v = local_api_post(
                    &cli.data_dir,
                    &format!("/api/templates/{}/spawn", urlencoding::encode(&template)),
                    serde_json::json!({ "name": name, "repo": repo, "node": node, "acknowledge_trust": trust }),
                    120,
                )?;
                println!("{}", serde_json::to_string_pretty(&v)?);
                Ok(())
            }
            SessionCommand::Import { file, repo, r#as } => {
                let file = std::path::absolute(&file).unwrap_or(file);
                let v = local_api_post(
                    &cli.data_dir,
                    "/api/sessions/import",
                    serde_json::json!({ "file": file.to_string_lossy(), "repo": repo, "name": r#as }),
                    300,
                )?;
                println!("{}", serde_json::to_string_pretty(&v)?);
                Ok(())
            }
        },
    }
}

/// `aspen report`: from the files the node saves, so it works while the node
/// is stopped too.
fn report_command(data_dir: &std::path::Path, weeks: usize, out: Option<PathBuf>) -> Result<()> {
    use aspen_node::measure;
    let kept =
        measure::Recorder::new(env!("CARGO_PKG_VERSION").into(), Some(data_dir)).weeks(weeks);
    if kept.is_empty() {
        anyhow::bail!(
            "there are no measurements in {}. A node saves them every 5 minutes, unless measuring is off (`aspen config measure`)",
            data_dir.join("measurements").display()
        );
    }
    let text = measure::report(&[kept]);
    if out.as_deref() == Some(std::path::Path::new("-")) {
        print!("{text}");
        return Ok(());
    }
    let path = out.unwrap_or_else(|| measure::report_name().into());
    // Never over a file that is there.
    std::fs::File::create_new(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()))
        .map_err(|e| anyhow::anyhow!("couldn't write {}: {e}", path.display()))?;
    println!("Wrote {}. Nothing was sent.", path.display());
    println!("Read it, then attach it to an issue if you want to: https://github.com/methodify/aspen/issues/new");
    println!("Issues there are public.");
    Ok(())
}

fn pidfile(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("aspen.pid")
}

fn state_path(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("daemon.json")
}

/// How the daemon was started — enough for `update --restart` to relaunch
/// it identically. The legacy aspen.pid is kept for older tooling.
pub(crate) fn write_daemon_state(
    data_dir: &std::path::Path,
    listen: std::net::SocketAddr,
    requested: std::net::SocketAddr,
    tls_listen: Option<std::net::SocketAddr>,
    tls_requested: Option<std::net::SocketAddr>,
    ui: Option<&std::path::Path>,
    headless: bool,
) {
    std::fs::create_dir_all(data_dir).ok();
    aspen_node::stops::forget_ask(data_dir);
    let state = serde_json::json!({
        "pid": std::process::id(),
        "listen": listen.to_string(),
        // What was asked for (may be port 0 = ephemeral) — restart re-uses
        // this, not the specific port the OS happened to hand out.
        "requested": requested.to_string(),
        // The separate https listener, when one was asked for (docs/TLS.md);
        // absent when https shares the main port.
        "tls_listen": tls_listen.map(|a| a.to_string()),
        "tls_requested": tls_requested.map(|a| a.to_string()),
        "ui": ui.map(|p| p.to_string_lossy()),
        "headless": headless,
        // Set by the autostart unit (autostart.rs): down/restart/update go
        // through the supervisor instead of signalling and re-spawning.
        "supervisor": std::env::var("ASPEN_SUPERVISOR").ok().filter(|s| !s.is_empty()),
        // Started with `up -d`: a keeper may start it again (keeper.rs).
        "detached": std::env::var_os("ASPEN_DETACHED").is_some(),
        "version": env!("CARGO_PKG_VERSION"),
        "started_at": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    });
    let _ = aspen_core::wholefile::write(&state_path(data_dir), state.to_string());
    let _ = std::fs::write(pidfile(data_dir), std::process::id().to_string());
}

pub(crate) fn remove_daemon_state(data_dir: &std::path::Path) {
    let _ = std::fs::remove_file(state_path(data_dir));
    let _ = std::fs::remove_file(pidfile(data_dir));
}

pub(crate) fn read_daemon_state(data_dir: &std::path::Path) -> Option<serde_json::Value> {
    let s = std::fs::read_to_string(state_path(data_dir)).ok()?;
    serde_json::from_str(&s).ok()
}

/// Revive whatever was live when the daemon last went away — cleanly
/// (`aspen down`, `update --restart`) or not (crash, power). The agents
/// table's `live` mark is maintained continuously, so no shutdown-time
/// ledger is needed. Sessions the operator stopped, or that exited on
/// their own, are not marked and stay down.
fn auto_revive(data_dir: &std::path::Path, node: Node) {
    // Legacy ledger from pre-0.1.7 daemons: honor it once, then retire it.
    let legacy = data_dir.join("resume.json");
    let mut names: Vec<String> = std::fs::read_to_string(&legacy)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let _ = std::fs::remove_file(&legacy);
    for n in node.inner.store.agents_marked_live().unwrap_or_default() {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    if names.is_empty() {
        return;
    }
    tokio::spawn(async move {
        // A beat for the listener to come up before sessions start talking.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        for name in names {
            if node.inner.live(&name).is_some() {
                continue; // taken back from its host
            }
            let how = match node.revive_agent(&name, true, None).await {
                Ok(_) => {
                    eprintln!("[aspen] revived @{name}");
                    "started_again"
                }
                Err(e) => {
                    eprintln!("[aspen] could not revive @{name}: {e:#}");
                    "failed"
                }
            };
            node.inner
                .measure
                .count(&aspen_node::measure::AGENTS_BACK, &[how]);
        }
    });
}

/// Re-exec self detached (new session, output to a log file), record the
/// child pid, and return. The child sees ASPEN_DETACHED and runs normally.
/// Restart the running daemon in the same mode and (requested) port. Reads
/// daemon.json, stops, waits for the port to free, and starts detached with
/// the same binary and parameters.
fn restart_daemon(data_dir: &std::path::Path) -> Result<()> {
    let state = read_daemon_state(data_dir)
        .ok_or_else(|| anyhow::anyhow!("no running daemon found (nothing to restart)"))?;
    if let Some(sup) = state["supervisor"].as_str() {
        // Supervised: the supervisor stops and starts; re-spawning here
        // would leave two owners of one daemon.
        println!("stopping daemon (via {sup}) …");
        autostart::supervised_stop(data_dir).transpose()?;
        println!("starting daemon (via {sup}) …");
        autostart::supervised_start(data_dir, sup)?;
        if let Some(st) = read_daemon_state(data_dir) {
            println!(
                "daemon restarted (pid {}); previous sessions are being revived.",
                st["pid"]
            );
        }
        return Ok(());
    }

    println!("stopping daemon …");
    stop_detached(data_dir)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while data_dir.join("daemon.json").exists() {
        if std::time::Instant::now() > deadline {
            anyhow::bail!("daemon did not shut down within 30s; start it with `aspen up -d`");
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    start_with(data_dir, &state)
}

/// Starts a detached node the way the one that wrote `daemon.json` was
/// started.
pub(crate) fn start_as_before(data_dir: &std::path::Path) -> Result<()> {
    let state = read_daemon_state(data_dir)
        .ok_or_else(|| anyhow::anyhow!("nothing says how the node was started"))?;
    start_with(data_dir, &state)
}

fn start_with(data_dir: &std::path::Path, state: &serde_json::Value) -> Result<()> {
    // The requested address (may be port 0 = ephemeral), not the specific
    // port the OS handed out.
    let listen: std::net::SocketAddr = state["requested"]
        .as_str()
        .or_else(|| state["listen"].as_str())
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| std::net::SocketAddr::from(([127, 0, 0, 1], 7420)));
    let tls_listen: Option<std::net::SocketAddr> = state["tls_requested"]
        .as_str()
        .or_else(|| state["tls_listen"].as_str())
        .and_then(|s| s.parse().ok());
    let ui = state["ui"].as_str().map(PathBuf::from);
    let headless = state["headless"].as_bool().unwrap_or(false);
    spawn_detached(data_dir, listen, tls_listen, ui.as_deref(), false, headless)
}

fn print_autostart(st: &autostart::Status) {
    if !st.supported {
        println!(
            "autostart: unsupported here{}",
            st.note
                .as_deref()
                .map(|n| format!(" — {n}"))
                .unwrap_or_default()
        );
        return;
    }
    let kind = st.kind.as_deref().unwrap_or("?");
    let how = match kind {
        "systemd" => "systemd --user unit",
        "launchd" => "LaunchAgent",
        "schtasks" => "Scheduled Task at logon",
        k => k,
    };
    if st.enabled {
        println!(
            "autostart: on — {how} {}{}",
            st.unit.as_deref().unwrap_or(""),
            st.path
                .as_deref()
                .map(|p| format!(" ({})", p.display()))
                .unwrap_or_default()
        );
        println!(
            "daemon:    {}",
            if st.supervised {
                "running under it"
            } else if read_daemon_state(&default_data_dir()).is_some() {
                "running, but started by hand (aspen restart brings it under the supervisor)"
            } else {
                "not running"
            }
        );
    } else {
        println!("autostart: off — would use a {how}");
    }
    if let Some(n) = &st.note {
        println!("note:      {n}");
    }
}

/// Get or set daemon start defaults (settings.json). Keys: headless, listen,
/// claude-args.
fn config_command(
    data_dir: &std::path::Path,
    key: Option<String>,
    value: Option<String>,
) -> Result<()> {
    use aspen_node::settings;
    let mut s = settings::load(data_dir);

    let show_all = || {
        println!(
            "headless    {}",
            s.daemon
                .headless
                .map(|b| b.to_string())
                .unwrap_or_else(|| "(unset → false)".into())
        );
        println!(
            "listen      {}",
            s.daemon
                .listen
                .clone()
                .unwrap_or_else(|| "(unset → 127.0.0.1:7420, or ephemeral if headless)".into())
        );
        println!(
            "tls-listen  {}   (a separate https port; unset → https shares listen)",
            s.daemon
                .tls_listen
                .clone()
                .unwrap_or_else(|| "(unset)".into())
        );
        println!(
            "tls-names   {}   (extra names the node's certificate covers)",
            s.tls_names.clone().unwrap_or_else(|| "(none)".into())
        );
        println!(
            "topology    {}",
            s.topology
                .clone()
                .unwrap_or_else(|| "(unset → open)".into())
        );
        println!(
            "claude-args {}",
            match s.harness.get("claude").map(|h| h.args.as_str()) {
                Some(a) if !a.is_empty() => a.to_owned(),
                _ => "(none)".into(),
            }
        );
        let u = &s.update;
        println!(
            "update      {}   (notify: check + badge, never apply; auto: apply when quiet)",
            u.mode.clone().unwrap_or_else(|| "(unset → notify)".into())
        );
        println!(
            "update-window {}   (HH:MM-HH:MM local; auto only fires inside it)",
            u.window.clone().unwrap_or_else(|| "(none)".into())
        );
        println!(
            "update-soak {}   (minimum release age before auto applies, e.g. 24h)",
            u.soak.clone().unwrap_or_else(|| "(none)".into())
        );
        println!(
            "update-skip {}   (a version to ignore)",
            u.skip.clone().unwrap_or_else(|| "(none)".into())
        );
        println!(
            "owner-name  {}   (your name, shown where the console said operator; unset uses git's user.name)",
            s.owner_name.clone().unwrap_or_else(|| "(unset)".into())
        );
        println!(
            "advertise   {}   (extra dial URLs peers may use for this node, comma-separated)",
            s.advertise.clone().unwrap_or_else(|| "(none)".into())
        );
        println!(
            "console-origins {}   (origins allowed to call the API cross-origin: the hosted console; comma-separated)",
            s.console_origins.clone().unwrap_or_else(|| format!("{} (default)", aspen_node::settings::DEFAULT_CONSOLE_ORIGINS))
        );
        println!(
            "memory-sync {}   (converge project memory with peers that also have it on)",
            if s.memory.on() { "on" } else { "off" }
        );
        println!(
            "measure     {}   (count and time how the node behaves, on this machine only; docs/MEASUREMENTS.md)",
            if s.measures() { "on" } else { "off" }
        );
        println!(
            "replicate   {}   (peer that receives this node's transcripts; off = none)",
            s.replication.to.clone().unwrap_or_else(|| "off".into())
        );
        println!(
            "update-check {}   (false = never contact the release channel)",
            u.check
                .map(|b| b.to_string())
                .unwrap_or_else(|| "(unset → true)".into())
        );
    };

    let Some(key) = key else {
        show_all();
        return Ok(());
    };

    // No value → show just this key by listing all (simple + consistent).
    let Some(value) = value else {
        show_all();
        return Ok(());
    };
    let clear = value == "-";

    match key.as_str() {
        "headless" => {
            s.daemon.headless = if clear {
                None
            } else {
                Some(
                    value
                        .parse::<bool>()
                        .map_err(|_| anyhow::anyhow!("headless takes true or false"))?,
                )
            };
        }
        "listen" => {
            s.daemon.listen = if clear {
                None
            } else {
                // Validate now so a typo fails here, not at next `up`.
                value
                    .parse::<std::net::SocketAddr>()
                    .map_err(|e| anyhow::anyhow!("listen must be host:port ({e})"))?;
                Some(value.clone())
            };
        }
        "tls-listen" => {
            s.daemon.tls_listen = if clear {
                None
            } else {
                value
                    .parse::<std::net::SocketAddr>()
                    .map_err(|e| anyhow::anyhow!("tls-listen must be host:port ({e})"))?;
                Some(value.clone())
            };
        }
        "tls-names" => {
            s.tls_names = if clear { None } else { Some(value.clone()) };
        }
        "topology" => {
            s.topology = if clear {
                None
            } else if value == "open" || value == "closed" {
                Some(value.clone())
            } else {
                anyhow::bail!("topology takes open or closed");
            };
        }
        "claude-args" => {
            settings::split_args(if clear { "" } else { &value }, None)?;
            s.harness.entry("claude".into()).or_default().args =
                if clear { String::new() } else { value.clone() };
        }
        "update" | "update-mode" => {
            s.update.mode = if clear { None } else { Some(value.clone()) };
        }
        "update-window" => {
            s.update.window = if clear { None } else { Some(value.clone()) };
        }
        "update-soak" => {
            s.update.soak = if clear { None } else { Some(value.clone()) };
        }
        "update-skip" => {
            s.update.skip = if clear {
                None
            } else {
                Some(value.trim_start_matches('v').to_owned())
            };
        }
        "memory-sync" => {
            let v = value.trim().to_ascii_lowercase();
            s.memory.sync = Some(matches!(v.as_str(), "on" | "true" | "1" | "yes"));
        }
        "measure" => {
            s.measure = match value.trim() {
                "-" => None,
                "on" => Some(true),
                "off" => Some(false),
                v => anyhow::bail!("measure takes on or off, not {v:?}"),
            };
        }
        "replicate" => {
            // `aspen config replicate <node>` | `off`
            let v = value.trim();
            s.replication.to = if v.is_empty() || v == "off" || v == "none" {
                None
            } else {
                Some(v.to_owned())
            };
        }
        "advertise" => {
            if !clear {
                for u in value.split(',').map(str::trim).filter(|u| !u.is_empty()) {
                    if !u.starts_with("ws://") && !u.starts_with("wss://") {
                        anyhow::bail!("advertise takes federation dial URLs (ws://host:port/api/federation/ws), got {u:?}");
                    }
                }
            }
            s.advertise = if clear { None } else { Some(value.clone()) };
        }
        "owner-name" => {
            s.owner_name = if clear {
                None
            } else {
                Some(value.trim().to_owned())
            };
        }
        "console-origins" => {
            if !clear {
                for o in value.split(',').map(str::trim).filter(|o| !o.is_empty()) {
                    if !(o.starts_with("https://")
                        || o.starts_with("http://localhost")
                        || o.starts_with("http://127.0.0.1"))
                    {
                        anyhow::bail!("console-origins takes origins like https://host, got {o:?}");
                    }
                }
            }
            s.console_origins = if clear { None } else { Some(value.clone()) };
        }
        "update-check" => {
            s.update.check = if clear {
                None
            } else {
                Some(
                    value
                        .parse::<bool>()
                        .map_err(|_| anyhow::anyhow!("update-check takes true or false"))?,
                )
            };
        }
        other => {
            anyhow::bail!(
                "unknown setting '{other}' (headless | listen | tls-listen | tls-names | topology | claude-args | advertise | console-origins | owner-name | replicate | memory-sync | measure | update | update-window | update-soak | update-skip | update-check)"
            )
        }
    }
    s.update.validate()?;
    settings::save(data_dir, &s)?;
    println!("set {key} = {}", if clear { "(cleared)" } else { &value });
    Ok(())
}

/// `aspen hook`: forward Claude Code's hook payload to the daemon. Quiet and
/// fast — this runs on the session's start path. Aspen's own sessions are
/// skipped (their environment carries our entrypoint).
/// A `ToolProvider` whose calls go to the node over HTTP; the bridge
/// process is stateless and lives as long as the harness keeps it.
struct BridgeProvider {
    api: String,
    token: Option<String>,
    agent: String,
    /// It serves a side copy, whose secret stands in for the token and the
    /// agent (copytools.rs).
    copy: Option<String>,
    tools: Vec<(String, String, serde_json::Value)>,
}

impl BridgeProvider {
    fn request(&self, method: &str, path: &str) -> ureq::Request {
        let mut r = match method {
            "POST" => ureq::post(&format!("{}{}", self.api, path)),
            _ => ureq::get(&format!("{}{}", self.api, path)),
        }
        // A copy's read of code on another machine takes 30 by itself.
        .timeout(std::time::Duration::from_secs(match self.copy {
            Some(_) => 60,
            None => 30,
        }));
        if let Some(t) = &self.token {
            r = r.set("x-aspen-token", t);
        }
        if let Some(c) = &self.copy {
            r = r.set("x-aspen-copy", c);
        }
        r
    }
    fn connect(
        api: String,
        token: Option<String>,
        agent: String,
        copy: Option<String>,
    ) -> Result<Self> {
        let mut me = Self {
            api,
            token,
            agent,
            copy,
            tools: Vec::new(),
        };
        let list = match me.copy {
            Some(_) => "/api/copy/tools".to_owned(),
            None => format!("/api/bridge/tools?agent={}", urlencode(&me.agent)),
        };
        let v: serde_json::Value = me
            .request("GET", &list)
            .call()
            .map_err(|e| anyhow::anyhow!("bridge: listing tools at {}: {e}", me.api))?
            .into_json()?;
        for t in v
            .get("tools")
            .and_then(|t| t.as_array())
            .cloned()
            .unwrap_or_default()
        {
            let name = t
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_owned();
            let desc = t
                .get("description")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_owned();
            let schema = t
                .get("input_schema")
                .cloned()
                .unwrap_or(serde_json::json!({ "type": "object" }));
            if !name.is_empty() {
                me.tools.push((name, desc, schema));
            }
        }
        Ok(me)
    }
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

impl aspen_core::ToolProvider for BridgeProvider {
    fn list(&self) -> Vec<aspen_core::ToolDef> {
        self.tools
            .iter()
            .map(|(n, d, s)| aspen_core::ToolDef {
                name: Box::leak(n.clone().into_boxed_str()),
                description: d.clone(),
                input_schema: s.clone(),
            })
            .collect()
    }
    fn call(&self, name: &str, args: serde_json::Value) -> std::result::Result<String, String> {
        // While the node restarts (an update), the agent keeps running
        // under its host and its call waits here (PROPOSALS-2026-12-A §H-2):
        // retry a node that does not answer, for up to 50 minutes.
        let body = serde_json::json!({ "agent": self.agent, "tool": name, "args": args });
        // A side copy ends with its node, so it has nothing to wait for.
        let (path, wait) = match self.copy {
            Some(_) => ("/api/copy/call", 0),
            None => ("/api/bridge/call", 50 * 60),
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(wait);
        let resp = loop {
            match self.request("POST", path).send_json(body.clone()) {
                Ok(r) => break r,
                Err(ureq::Error::Transport(e)) if std::time::Instant::now() < deadline => {
                    let _ = e;
                    std::thread::sleep(std::time::Duration::from_secs(2));
                }
                Err(e) => return Err(format!("bridge: the node did not answer: {e}")),
            }
        };
        let v: serde_json::Value = resp
            .into_json()
            .map_err(|e| format!("bridge: bad reply: {e}"))?;
        let text = v
            .get("text")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_owned();
        if v.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false) {
            Err(text)
        } else {
            Ok(text)
        }
    }
}

/// `aspen mcp`: newline-delimited JSON-RPC (MCP over stdio) in, replies out.
fn mcp_bridge() -> Result<()> {
    let api = std::env::var("ASPEN_NODE_API")
        .map_err(|_| anyhow::anyhow!("aspen mcp: ASPEN_NODE_API is not set"))?;
    let set = |k: &str| std::env::var(k).ok().filter(|t| !t.is_empty());
    let copy = set("ASPEN_COPY_SECRET");
    let (agent, token) = match &copy {
        Some(_) => (String::new(), None),
        None => (
            set("ASPEN_AGENT")
                .ok_or_else(|| anyhow::anyhow!("aspen mcp: ASPEN_AGENT is not set"))?,
            set("ASPEN_NODE_TOKEN"),
        ),
    };
    let is_copy = copy.is_some();
    let provider = BridgeProvider::connect(api, token, agent, copy)?;
    let mut server = aspen_claude::mcp::McpServer::from_provider(std::sync::Arc::new(provider));
    if is_copy {
        server = server.with_instructions(
            "Aspen's tools for a side copy. They read a project: its Brief, work items, files, \
             memory, standards, and code. They change nothing and reach nobody.",
        );
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    let mut line = String::new();
    loop {
        line.clear();
        let n = std::io::BufRead::read_line(&mut stdin.lock(), &mut line)?;
        if n == 0 {
            return Ok(());
        }
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(line.trim()) else {
            continue;
        };
        if msg.get("id").is_none() {
            continue; // a notification: nothing to send back over stdio
        }
        let reply = server.handle(&msg);
        writeln!(out, "{}", serde_json::to_string(&reply)?)?;
        out.flush()?;
    }
}

fn hook_relay(data_dir: &std::path::Path) -> Result<()> {
    if std::env::var("CLAUDE_CODE_ENTRYPOINT").as_deref() == Ok("aspen")
        || std::env::var("CODEX_INTERNAL_ORIGINATOR_OVERRIDE").as_deref() == Ok("aspen")
    {
        return Ok(());
    }
    let mut input = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
    let body: serde_json::Value = serde_json::from_str(&input).unwrap_or(serde_json::json!({}));
    let Some(state) = read_daemon_state(data_dir) else {
        return Ok(());
    };
    let Some(listen) = state["listen"].as_str() else {
        return Ok(());
    };
    let req = crate::status::with_token(
        ureq::post(&format!("http://{}/api/hooks/session", dial_addr(listen)))
            .timeout(std::time::Duration::from_secs(2)),
        data_dir,
    );
    let _ = req.send_json(body);
    Ok(())
}

/// POST to the running daemon's API (token from the data dir when the
/// listener is beyond loopback); errors carry the daemon's message.
pub(crate) fn local_api_post(
    data_dir: &std::path::Path,
    path: &str,
    body: serde_json::Value,
    timeout_secs: u64,
) -> Result<serde_json::Value> {
    let state = read_daemon_state(data_dir)
        .ok_or_else(|| anyhow::anyhow!("no running daemon (start it with `aspen up -d`)"))?;
    let listen = state["listen"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("daemon state has no listen address"))?;
    let req = crate::status::with_token(
        ureq::post(&format!("http://{}{}", dial_addr(listen), path))
            .timeout(std::time::Duration::from_secs(timeout_secs)),
        data_dir,
    );
    match req.send_json(body) {
        Ok(resp) => Ok(resp.into_json::<serde_json::Value>()?),
        Err(ureq::Error::Status(code, resp)) => {
            let text = resp.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_owned))
                .unwrap_or(text);
            Err(anyhow::anyhow!("{code}: {msg}"))
        }
        Err(e) => Err(anyhow::anyhow!("{e}")),
    }
}

fn claude_settings_path() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs_home().join(".claude"))
        .join("settings.json")
}

/// The hook command line: this binary, this data dir, `hook`.
fn hook_command_line(data_dir: &std::path::Path) -> Result<String> {
    let exe = std::env::current_exe()?;
    Ok(format!(
        "\"{}\" --data-dir \"{}\" hook",
        exe.display(),
        data_dir.display()
    ))
}

fn is_our_hook(entry: &serde_json::Value) -> bool {
    entry["hooks"].as_array().is_some_and(|hs| {
        hs.iter().any(|h| {
            h["command"]
                .as_str()
                .is_some_and(|c| c.contains("aspen") && c.trim_end().ends_with(" hook"))
        })
    })
}

fn codex_hooks_path() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs_home().join(".codex"))
        .join("hooks.json")
}

fn hooks_command(data_dir: &std::path::Path, cmd: HooksCommand, harness: &str) -> Result<()> {
    // Codex reads the same `{hooks: {Event: [{hooks: [{type, command}]}]}}`
    // shape from its own file (CODEX_RUNTIME_REFERENCE.md §1), and its
    // SessionStart payload carries the same fields, so one relay serves both.
    let path = match harness {
        "claude" => claude_settings_path(),
        "codex" => codex_hooks_path(),
        other => anyhow::bail!("unknown harness {other:?}: claude or codex"),
    };
    let mut settings: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if !settings.is_object() {
        anyhow::bail!("{} is not a JSON object", path.display());
    }
    let events = ["SessionStart", "SessionEnd"];
    match cmd {
        HooksCommand::Status => {
            for ev in events {
                let installed = settings["hooks"][ev]
                    .as_array()
                    .is_some_and(|a| a.iter().any(is_our_hook));
                println!(
                    "{ev:<13} {}",
                    if installed {
                        "installed"
                    } else {
                        "not installed"
                    }
                );
            }
            println!("settings: {}", path.display());
            Ok(())
        }
        HooksCommand::Install => {
            let line = hook_command_line(data_dir)?;
            let hooks = settings
                .as_object_mut()
                .unwrap()
                .entry("hooks")
                .or_insert_with(|| serde_json::json!({}));
            if !hooks.is_object() {
                anyhow::bail!("settings.hooks is not an object");
            }
            for ev in events {
                let arr = hooks
                    .as_object_mut()
                    .unwrap()
                    .entry(ev)
                    .or_insert_with(|| serde_json::json!([]));
                let Some(list) = arr.as_array_mut() else {
                    anyhow::bail!("settings.hooks.{ev} is not an array");
                };
                list.retain(|e| !is_our_hook(e));
                list.push(serde_json::json!({
                    "hooks": [{ "type": "command", "command": line, "timeout": 5 }]
                }));
            }
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(&path, serde_json::to_string_pretty(&settings)?)?;
            println!(
                "installed SessionStart + SessionEnd hooks in {}",
                path.display()
            );
            println!("  {line}");
            println!("Sessions started, resumed, or forked outside Aspen now reach the daemon within a second (new claude processes only).");
            Ok(())
        }
        HooksCommand::Uninstall => {
            let mut removed = 0;
            if let Some(hooks) = settings.get_mut("hooks").and_then(|h| h.as_object_mut()) {
                for ev in events {
                    if let Some(list) = hooks.get_mut(ev).and_then(|a| a.as_array_mut()) {
                        let before = list.len();
                        list.retain(|e| !is_our_hook(e));
                        removed += before - list.len();
                        if list.is_empty() {
                            hooks.remove(ev);
                        }
                    }
                }
                if hooks.is_empty() {
                    settings.as_object_mut().unwrap().remove("hooks");
                }
            }
            std::fs::write(&path, serde_json::to_string_pretty(&settings)?)?;
            println!(
                "removed {removed} hook entr{} from {}",
                if removed == 1 { "y" } else { "ies" },
                path.display()
            );
            Ok(())
        }
    }
}

fn spawn_detached(
    data_dir: &std::path::Path,
    listen: std::net::SocketAddr,
    tls_listen: Option<std::net::SocketAddr>,
    ui: Option<&std::path::Path>,
    no_resume: bool,
    headless: bool,
) -> Result<()> {
    use std::process::{Command, Stdio};

    // Say it here, before a child has to fail and say it in the log.
    drop(onenode::hold(data_dir)?);
    let log_path = data_dir.join("aspen.log");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    let log_err = log.try_clone()?;

    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe); // quiet: DETACHED_PROCESS below — no console at all
    cmd.arg("--data-dir")
        .arg(data_dir)
        .arg("up")
        .arg("--listen")
        .arg(listen.to_string());
    if let Some(t) = tls_listen {
        cmd.arg("--tls-listen").arg(t.to_string());
    }
    if let Some(ui) = ui {
        cmd.arg("--ui").arg(ui);
    }
    if no_resume {
        cmd.arg("--no-resume");
    }
    // Pin the resolved headless decision so the re-exec'd child doesn't
    // re-derive it from config (which could flip a --no-headless back on).
    cmd.arg(if headless {
        "--headless"
    } else {
        "--no-headless"
    });
    cmd.env("ASPEN_DETACHED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err));

    // Detach from the controlling terminal so closing it doesn't SIGHUP us.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        cmd.creation_flags(0x0000_0008 | 0x0000_0200);
    }

    let mut child = cmd.spawn()?;

    // Don't declare success until the child proves it: daemon.json is only
    // written after the listener binds, so wait for it to carry the child's
    // pid — and surface the log if the child dies instead (e.g. the port is
    // already taken, which on WSL2 includes ports the *other* side of the
    // machine forwards).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        if read_daemon_state(data_dir).and_then(|s| s.get("pid").and_then(|p| p.as_u64()))
            == Some(child.id() as u64)
        {
            break;
        }
        if let Some(status) = child.try_wait()? {
            eprintln!("aspen failed to start (exit {status}). Last log lines:");
            print_log_tail(&log_path, 6);
            anyhow::bail!(
                "daemon did not start — if the port is in use, pick another with `aspen up -d --listen 127.0.0.1:<port>`"
            );
        }
        if std::time::Instant::now() > deadline {
            anyhow::bail!(
                "daemon (pid {}) has not confirmed startup after 15s — check {}",
                child.id(),
                log_path.display()
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    std::fs::write(pidfile(data_dir), child.id().to_string())?;
    keeper::start(data_dir);
    // Port 0 means the OS chose — read the actual address the child bound.
    let actual = read_daemon_state(data_dir)
        .and_then(|s| s.get("listen").and_then(|l| l.as_str().map(str::to_owned)))
        .unwrap_or_else(|| listen.to_string());
    println!(
        "aspen started detached (pid {}) on {}\n  logs: {}\n  stop: aspen --data-dir {} down",
        child.id(),
        console_url(data_dir, &actual),
        log_path.display(),
        data_dir.display(),
    );
    Ok(())
}

/// Where the CLI dials a daemon that bound `listen`: a wildcard bind
/// (0.0.0.0 / [::]) is not a connectable address — Windows refuses it
/// outright (os error 10049) — so dial loopback instead.
pub(crate) fn dial_addr(listen: &str) -> String {
    listen
        .replacen("0.0.0.0:", "127.0.0.1:", 1)
        .replacen("[::]:", "[::1]:", 1)
}

/// The console URL for a listen address — with the node token when the
/// listener is beyond loopback (the API requires it there; the console
/// keeps it once opened this way).
pub(crate) fn console_url(data_dir: &std::path::Path, listen: &str) -> String {
    let is_lo = |a: &str| {
        a.parse::<std::net::SocketAddr>()
            .map(|a| a.ip().is_loopback())
            .unwrap_or(true)
    };
    // The daemon wants the token when either listener reaches out.
    let tls_out = read_daemon_state(data_dir)
        .and_then(|st| st["tls_listen"].as_str().map(str::to_owned))
        .is_some_and(|t| !is_lo(&t));
    let loopback = is_lo(listen) && !tls_out;
    // 0.0.0.0 isn't an address a browser can open; say localhost for the
    // local user (other machines use this host's name/IP with the token).
    let host = listen
        .replacen("0.0.0.0", "localhost", 1)
        .replacen("[::]", "localhost", 1);
    if loopback {
        return format!("http://{host}");
    }
    match std::fs::read_to_string(data_dir.join("api-token")) {
        Ok(t) => format!("http://{host}/?token={}", t.trim()),
        Err(_) => format!("http://{host}"),
    }
}

fn print_log_tail(log_path: &std::path::Path, n: usize) {
    if let Ok(text) = std::fs::read_to_string(log_path) {
        let lines: Vec<&str> = text.lines().collect();
        for line in lines.iter().rev().take(n).rev() {
            eprintln!("  | {line}");
        }
    }
}

/// Direct children of a process (Windows), by ParentProcessId.
#[cfg(windows)]
fn windows_children(pid: u32) -> Vec<u32> {
    aspen_node::gitstate::quiet_command("powershell")
        .args([
            "-NoProfile",
            "-Command",
            &format!(
                "Get-CimInstance Win32_Process -Filter 'ParentProcessId={pid}' | Select-Object -ExpandProperty ProcessId"
            ),
        ])
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The agents whose hosts run now without a node or beside one
/// (PROPOSALS-2026-12-A), for `aspen down` and `aspen status`.
pub(crate) fn hosted_agents(data_dir: &std::path::Path) -> Vec<String> {
    aspen_core::host::registries(&data_dir.join("hosts"))
        .into_iter()
        .filter(|(_, r)| r.exited.is_none() && process_alive(r.host_pid))
        .map(|(_, r)| format!("@{}", r.agent))
        .collect()
}

/// Is a process with this pid alive? Unix: kill(0). Windows: tasklist.
pub(crate) fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }
    #[cfg(windows)]
    {
        // quiet: a bare tasklist flashed a console for every liveness poll
        // (the cascade seen during `aspen update` on Windows).
        aspen_node::gitstate::quiet_command("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
            .unwrap_or(false)
    }
}

/// Stop the daemon. Graceful first — POST /api/shutdown runs the same
/// ladder as SIGTERM on every platform (Windows has no SIGTERM, and a
/// detached process has no window for taskkill to close). Falls back to a
/// forced kill only when the API doesn't answer. State is cleared only once
/// the process is confirmed gone; a daemon we failed to stop stays visible.
pub(crate) fn stop_detached(data_dir: &std::path::Path) -> Result<()> {
    let path = pidfile(data_dir);
    let state = read_daemon_state(data_dir);
    let pid: u32 = state
        .as_ref()
        .and_then(|s| s.get("pid").and_then(|p| p.as_u64()))
        .map(|p| p as u32)
        .or_else(|| {
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| s.trim().parse().ok())
        })
        .ok_or_else(|| anyhow::anyhow!("no running detached node found ({})", path.display()))?;

    if !process_alive(pid) {
        remove_daemon_state(data_dir);
        anyhow::bail!("process {pid} not running (cleared stale state)");
    }

    // 0. Supervised (autostart.rs): stop through the supervisor, which
    // signals the daemon into the same ladder and, unlike a bare signal,
    // does not then restart it.
    if let Some(r) = autostart::supervised_stop(data_dir) {
        r?;
        println!("stopped (pid {pid}, via the supervisor)");
        return Ok(());
    }

    // Its keeper leaves it stopped, however it ends.
    aspen_node::stops::ask(data_dir, pid);
    let r = stop_running(data_dir, state.as_ref(), pid);
    if r.is_err() {
        aspen_node::stops::forget_ask(data_dir);
    }
    r
}

fn stop_running(
    data_dir: &std::path::Path,
    state: Option<&serde_json::Value>,
    pid: u32,
) -> Result<()> {
    // 1. Graceful, over the API.
    let listen = state.and_then(|s| s["listen"].as_str().map(str::to_owned));
    let mut graceful = false;
    if let Some(listen) = &listen {
        let req = crate::status::with_token(
            ureq::post(&format!("http://{}/api/shutdown", dial_addr(listen)))
                .timeout(std::time::Duration::from_secs(3)),
            data_dir,
        );
        graceful = req.send_json(serde_json::json!({})).is_ok();
    }

    // 2. Fallback: signal (unix = still graceful) / forced kill (windows).
    if !graceful {
        #[cfg(unix)]
        {
            if unsafe { libc::kill(pid as i32, libc::SIGTERM) } != 0 {
                anyhow::bail!("could not signal process {pid}");
            }
        }
        #[cfg(windows)]
        {
            // The session processes go down too (they revive via their live
            // marks on the next `up`) — but NOT with `/T` on the daemon: when
            // the daemon launched us (the unattended updater is its child),
            // a tree kill takes the updater with it, mid-update. So: each
            // child subtree except our own, then the daemon alone.
            let me = std::process::id();
            // Agent hosts outlive the node (PROPOSALS-2026-12-A): never theirs.
            let hosts: Vec<u32> = aspen_core::host::registries(&data_dir.join("hosts"))
                .into_iter()
                .map(|(_, r)| r.host_pid)
                .collect();
            for child in windows_children(pid) {
                if child == me || hosts.contains(&child) {
                    continue;
                }
                let _ = aspen_node::gitstate::quiet_command("taskkill")
                    .args(["/F", "/T", "/PID", &child.to_string()])
                    .status();
            }
            let ok = aspen_node::gitstate::quiet_command("taskkill")
                .args(["/F", "/PID", &pid.to_string()])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                anyhow::bail!(
                    "could not stop process {pid} (try Task Manager / `taskkill /F /PID {pid}`)"
                );
            }
        }
    }

    // 3. Wait for it to actually go. On a clean exit the daemon removes its
    // own state file; after a forced kill we clean up for it.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while process_alive(pid) {
        if std::time::Instant::now() > deadline {
            anyhow::bail!("process {pid} still running after 30s");
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    if !graceful {
        remove_daemon_state(data_dir);
    }
    println!(
        "aspen node (pid {pid}) stopped{}",
        if graceful { "" } else { " (forced)" }
    );
    Ok(())
}

/// After a mesh mutation, ask a running daemon to apply it live. Returns
/// whether a daemon was reached. Never fatal: the files are the source of
/// truth and the next `aspen up` reads them anyway.
fn notify_daemon_reload(data_dir: &std::path::Path) -> bool {
    let Some(state) = read_daemon_state(data_dir) else {
        return false;
    };
    let Some(listen) = state["listen"].as_str() else {
        return false;
    };
    let req = crate::status::with_token(
        ureq::post(&format!("http://{}/api/mesh/reload", dial_addr(listen)))
            .timeout(std::time::Duration::from_secs(5)),
        data_dir,
    );
    match req.send_json(serde_json::json!({})) {
        Ok(resp) => {
            let v: serde_json::Value = resp.into_json().unwrap_or_default();
            println!(
                "daemon: {}",
                v["summary"].as_str().unwrap_or("mesh reloaded")
            );
            true
        }
        Err(e) => {
            println!("(daemon not reloaded: {e} — it reads mesh files at next start, or run `aspen mesh reload`)");
            false
        }
    }
}

pub(crate) fn relative(epoch: f64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(epoch);
    let s = (now - epoch).max(0.0) as u64;
    if s < 60 {
        format!("{s}s ago")
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else {
        format!("{}h ago", s / 3600)
    }
}

/// The import preflight, for a terminal.
fn print_bundle_plan(p: &serde_json::Value) {
    let m = &p["manifest"];
    println!(
        "bundle from {} · repo {} ({}) · aspen v{}{}",
        m["source_node"].as_str().unwrap_or("?"),
        m["repo"]["basename"].as_str().unwrap_or("?"),
        m["repo"]["branch"].as_str().unwrap_or("-"),
        m["aspen_version"].as_str().unwrap_or("?"),
        if m["sealed"].as_bool() == Some(true) {
            " · sealed"
        } else {
            ""
        }
    );
    println!(
        "into {} as {} · repo files in bundle {} ({} missing here)",
        p["target"].as_str().unwrap_or("?"),
        p["mode"].as_str().unwrap_or("?"),
        p["repo"]["files"],
        p["repo"]["missing_here"]
    );
    for s in p["sessions"].as_array().into_iter().flatten() {
        println!(
            "  session {} {} — {}{}",
            s["id"]
                .as_str()
                .unwrap_or("?")
                .chars()
                .take(8)
                .collect::<String>(),
            s["name"]
                .as_str()
                .map(|n| format!("@{n}"))
                .unwrap_or_else(|| "(no name)".into()),
            s["action"].as_str().unwrap_or(""),
            s["title"]
                .as_str()
                .map(|t| format!(" · {}", t.chars().take(50).collect::<String>()))
                .unwrap_or_default()
        );
    }
    println!(
        "  memory: {} new, {} conflicting (kept beside)",
        p["memory"]["new"], p["memory"]["conflicts"]
    );
    for n in p["names"].as_array().into_iter().flatten() {
        println!(
            "  name @{} → @{} ({})",
            n["name"].as_str().unwrap_or("?"),
            n["as"].as_str().unwrap_or("?"),
            n["action"].as_str().unwrap_or("")
        );
    }
    for w in p["warnings"].as_array().into_iter().flatten() {
        println!("  warning: {}", w.as_str().unwrap_or(""));
    }
    for b in p["blockers"].as_array().into_iter().flatten() {
        println!("  BLOCKED: {}", b.as_str().unwrap_or(""));
    }
}

fn fmt_day(ts: Option<i64>) -> String {
    ts.and_then(aspen_node::when::day)
        .unwrap_or_else(|| "?".into())
}

/// `aspen tls …` (docs/TLS.md).
fn tls_command(data_dir: &std::path::Path, cmd: TlsCommand) -> Result<()> {
    use aspen_node::mesh::MeshFiles;
    use aspen_node::tls;
    let files = MeshFiles::new(data_dir);
    match cmd {
        TlsCommand::Status => {
            // Prefer the daemon's view (it knows the port and the loop);
            // fall back to the files when it is down.
            let live = read_daemon_state(data_dir).and_then(|st| {
                let listen = st["listen"].as_str()?.to_owned();
                let base = format!("http://{}", dial_addr(&listen));
                status::query(&base, "/api/tls", data_dir, &listen).ok()
            });
            let mesh = files.load_mesh()?;
            let mesh_name = mesh.as_ref().map(|m| m.mesh.clone());
            let root_here = files.load_root()?.is_some();
            match (&mesh_name, live.as_ref()) {
                (None, _) => {
                    println!(
                        "this node is not in a mesh; TLS certificates come from the mesh root"
                    );
                    return Ok(());
                }
                (Some(m), _) => println!(
                    "mesh:   {m}{}",
                    if root_here { " (root key here)" } else { "" }
                ),
            }
            let ca = mesh_name
                .as_deref()
                .and_then(|m| files.tls_ca(m).ok().flatten());
            match &ca {
                Some(c) => println!(
                    "CA:     {}
        sha256 {}
        valid until {}",
                    if root_here {
                        "minted here (tls-ca.key)"
                    } else {
                        "learned from the root's roster"
                    },
                    c.fingerprint(),
                    fmt_day(tls::ca_not_after(&c.der))
                ),
                None if root_here => println!(
                    "CA:     none yet — minted on the first request, or now with `aspen tls ca`"
                ),
                // Only a linked root sends one, and an organization's root
                // is on no machine.
                None => match mesh.as_ref().and_then(tls::org_name) {
                    Some(org) => println!(
                        "CA:     none — {org} doesn't give its machines an https certificate"
                    ),
                    None => {
                        println!("CA:     not known here yet — arrives in the root's next roster")
                    }
                },
            }
            match tls::leaf_info(data_dir)? {
                Some(l) => {
                    println!(
                        "leaf:   valid {} → {}
        sha256 {}
        names: {}",
                        fmt_day(Some(l.not_before)),
                        fmt_day(Some(l.not_after)),
                        l.fingerprint,
                        l.names.join(", ")
                    );
                }
                None => println!("leaf:   none installed"),
            }
            if let Some(v) = &live {
                match v["https_port"].as_u64() {
                    Some(p) => println!(
                        "https:  port {p}{}, {}",
                        if v["separate_port"].as_bool() == Some(true) { "" } else { " (same port as http)" },
                        if v["leaf"]["serving"].as_bool() == Some(true) { "serving the leaf" } else { "no certificate loaded" }
                    ),
                    None => println!("https:  off — every listener is loopback-only, nothing to certify (aspen config listen 0.0.0.0:7420)"),
                }
                if let Some(names) = v["names"].as_array() {
                    let cur: Vec<&str> = names.iter().filter_map(|n| n.as_str()).collect();
                    println!("names now: {}", cur.join(", "));
                    if v["leaf"]["covers_current_names"].as_bool() == Some(false) {
                        println!("        (the leaf does not cover all of them; renewal is due)");
                    }
                }
                if let Some(e) = v["last_error"].as_str() {
                    println!("last renewal error: {e}");
                }
            } else {
                println!("daemon: not running (this is the on-disk view)");
            }
            Ok(())
        }
        TlsCommand::Ca { dns_suffix, rotate } => {
            let ca = if rotate {
                tls::ca_rotate(&files, &dns_suffix)?
            } else {
                tls::ca_ensure(&files, &dns_suffix)?
            };
            println!(
                "mesh CA for '{}':
  sha256 {}
  valid until {}
  {}",
                ca.mesh,
                ca.fingerprint(),
                fmt_day(tls::ca_not_after(&ca.der)),
                if rotate {
                    "rotated: every member re-requests its leaf on its next check; trust the new CA on every computer again"
                } else {
                    "members learn it from this node's roster and request their leaves over the link"
                }
            );
            notify_daemon_reload(data_dir);
            Ok(())
        }
        TlsCommand::Trust {
            check,
            remove,
            print,
            system,
            yes,
        } => {
            use aspen_node::truststore;
            let mesh = files
                .load_mesh()?
                .ok_or_else(|| anyhow::anyhow!("this node has not joined a mesh"))?;
            let ca = files.tls_ca(&mesh.mesh)?.ok_or_else(|| {
                anyhow::anyhow!(
                    "this node knows no TLS CA for '{}' yet — it arrives in the root's next roster (or run `aspen tls ca` on the root)",
                    mesh.mesh
                )
            })?;
            ca.verify_against(&mesh.root_public)
                .context("the CA on file is not signed by this mesh's root")?;
            if print {
                let p = truststore::materialize(data_dir, &ca)?;
                print!("{}", std::fs::read_to_string(&p)?);
                eprintln!("(also at {})", p.display());
                return Ok(());
            }
            println!("mesh CA '{}'  sha256 {}", ca.mesh, ca.fingerprint());
            let stores = truststore::stores(&ca);
            if stores.is_empty() {
                println!("no trust store known on this platform; `aspen tls trust --print` gives the certificate for a hand install");
                return Ok(());
            }
            let mark = |s: &truststore::Store| match s.installed {
                Some(true) => "✓ trusted",
                Some(false) => "– not yet",
                None => "? unknown",
            };
            for s in &stores {
                println!("  {:<10} {}", mark(s), s.label);
            }
            if check {
                return Ok(());
            }
            let mut ids: Vec<String> = stores
                .iter()
                .filter(|s| s.writable && !s.needs_terminal)
                .filter(|s| remove || s.installed != Some(true))
                .map(|s| s.id.clone())
                .collect();
            if system {
                if let Some(s) = stores.iter().find(|s| s.id == "linux-system") {
                    if remove || s.installed != Some(true) {
                        ids.push(s.id.clone());
                    }
                }
            }
            if ids.is_empty() {
                println!(
                    "{}",
                    if remove {
                        "nothing to remove."
                    } else {
                        "nothing to do: every store the node can write already trusts it."
                    }
                );
            } else {
                println!();
                println!(
                    "{}:",
                    if remove {
                        "will remove it from"
                    } else {
                        "will add it to"
                    }
                );
                for s in stores.iter().filter(|s| ids.contains(&s.id)) {
                    println!(
                        "  - {}
      {}",
                        s.label, s.detail
                    );
                }
                if !yes {
                    print!("proceed? [y/N] ");
                    use std::io::Write as _;
                    std::io::stdout().flush().ok();
                    let mut line = String::new();
                    std::io::stdin().read_line(&mut line).ok();
                    if !matches!(line.trim(), "y" | "Y" | "yes") {
                        println!("left as is.");
                        return Ok(());
                    }
                }
                let sys_ids: Vec<String> = ids
                    .iter()
                    .filter(|i| *i == "linux-system")
                    .cloned()
                    .collect();
                let other: Vec<String> = ids
                    .iter()
                    .filter(|i| *i != "linux-system")
                    .cloned()
                    .collect();
                if !other.is_empty() {
                    for o in truststore::apply(data_dir, &ca, &other, remove) {
                        println!("  {} {}: {}", if o.ok { "✓" } else { "✗" }, o.id, o.detail);
                    }
                }
                if !sys_ids.is_empty() {
                    // Root work stays in the terminal: sudo asks here.
                    let pem = truststore::materialize(data_dir, &ca)?;
                    let s = stores.iter().find(|s| s.id == "linux-system").unwrap();
                    let cmd = s
                        .command
                        .clone()
                        .unwrap_or_default()
                        .replace("<mesh-ca.crt>", &pem.to_string_lossy());
                    let cmd = if remove {
                        cmd.replace("cp ", "rm -f ").replacen(
                            &format!("{} ", pem.to_string_lossy()),
                            "",
                            1,
                        )
                    } else {
                        cmd
                    };
                    println!("  system anchors: {cmd}");
                    let st = aspen_core::quiet_command("sh")
                        .arg("-c")
                        .arg(&cmd)
                        .status()?;
                    println!("  {} linux-system", if st.success() { "✓" } else { "✗" });
                }
            }
            let after = truststore::stores(&ca);
            println!();
            for s in after
                .iter()
                .filter(|s| s.needs_terminal && s.installed != Some(true) && !remove)
            {
                println!(
                    "by hand — {}:
  {}{}",
                    s.label,
                    s.detail,
                    s.command
                        .as_ref()
                        .map(|c| format!(
                            "
  {c}"
                        ))
                        .unwrap_or_default()
                );
            }
            if !remove {
                println!("phones: download the CA from the console (Settings → Members and relays → download CA) or `aspen tls trust --print`, then install it in Settings (iOS: also enable full trust under Certificate Trust Settings).");
            }
            Ok(())
        }
        TlsCommand::Renew => {
            let v = local_api_post(data_dir, "/api/tls/renew", serde_json::json!({}), 60)?;
            println!("{}", v["summary"].as_str().unwrap_or("renewed"));
            Ok(())
        }
        TlsCommand::Request => {
            let id = files
                .load_identity()?
                .ok_or_else(|| anyhow::anyhow!("no identity on this node"))?;
            let mesh = files
                .load_mesh()?
                .ok_or_else(|| anyhow::anyhow!("this node has not joined a mesh"))?;
            // Names as the daemon computes them (the same code), so a leaf
            // from this path is exactly what the loop would have asked for.
            let names = tls::leaf_names_for(Some(data_dir));
            let csr = tls::build_csr(data_dir, &id.node, &names)?;
            let blob = aspen_wire::identity::to_blob(
                "tls-req",
                &tls::TlsRequest {
                    node: id.node.clone(),
                    mesh: mesh.mesh,
                    csr,
                },
            )?;
            println!(
                "request for '{}' covering {} — run `aspen tls sign <blob>` where the root key lives, then `aspen tls install <bundle>` here:
{blob}",
                id.node,
                names.join(", ")
            );
            Ok(())
        }
        TlsCommand::Sign { blob } => {
            let req: tls::TlsRequest = aspen_wire::identity::from_blob("tls-req", &blob)?;
            let root = files.load_root()?.ok_or_else(|| {
                anyhow::anyhow!("no root key here — run this on the mesh's root node")
            })?;
            if req.mesh != root.mesh {
                anyhow::bail!(
                    "that request is for mesh '{}'; this root is '{}'",
                    req.mesh,
                    root.mesh
                );
            }
            let names = tls::csr_names(&req.csr)?;
            let ca = tls::ca_ensure(&files, &[])?;
            let leaf = tls::sign_csr(&files, &req.csr)?;
            let bundle = aspen_wire::identity::to_blob(
                "tls-cert",
                &tls::TlsBundle {
                    node: req.node.clone(),
                    leaf,
                    ca,
                },
            )?;
            println!(
                "signed a 90-day certificate for '{}' covering {} — run `aspen tls install <bundle>` there:
{bundle}",
                req.node,
                names.join(", ")
            );
            Ok(())
        }
        TlsCommand::Install { blob } => {
            let b: tls::TlsBundle = aspen_wire::identity::from_blob("tls-cert", &blob)?;
            let mesh = files
                .load_mesh()?
                .ok_or_else(|| anyhow::anyhow!("this node has not joined a mesh"))?;
            b.ca.verify_against(&mesh.root_public)
                .context("the bundle's CA is not signed by this mesh's root")?;
            files.set_tls_ca(&b.ca)?;
            tls::install_leaf(data_dir, &b.leaf, &b.ca.der)?;
            let info = tls::leaf_info(data_dir)?
                .ok_or_else(|| anyhow::anyhow!("leaf unreadable after install"))?;
            println!(
                "installed: valid until {}, names {}",
                fmt_day(Some(info.not_after)),
                info.names.join(", ")
            );
            if !notify_daemon_reload(data_dir) {
                println!("(no running daemon; it loads the certificate at start)");
            }
            Ok(())
        }
    }
}

fn git_user_name() -> Option<String> {
    let out = aspen_node::gitstate::quiet_command("git")
        .args(["config", "--global", "user.name"])
        .output()
        .ok()?;
    let n = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (out.status.success() && !n.is_empty()).then_some(n)
}

pub(crate) fn local_api_get(data_dir: &std::path::Path, path: &str) -> Result<serde_json::Value> {
    let state = read_daemon_state(data_dir)
        .ok_or_else(|| anyhow::anyhow!("no running daemon (start it with `aspen up -d`)"))?;
    let listen = state["listen"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("daemon state has no listen address"))?;
    let req = crate::status::with_token(
        ureq::get(&format!("http://{}{}", dial_addr(listen), path))
            .timeout(std::time::Duration::from_secs(10)),
        data_dir,
    );
    Ok(req.call()?.into_json::<serde_json::Value>()?)
}

/// `aspen people …` (PROPOSALS-2026-12-I Part 2 §5.1).
fn people_command(data_dir: &std::path::Path, cmd: PeopleCommand) -> Result<()> {
    let files = aspen_node::mesh::MeshFiles::new(data_dir);
    match cmd {
        PeopleCommand::Add { name } => {
            // The daemon adds them: it knows which nodes run Part 2.
            let v = local_api_post(
                data_dir,
                "/api/mesh/people",
                serde_json::json!({ "name": name }),
                30,
            )?;
            println!(
                "added {} — id {}, handle {} (address: @person:{})",
                v["name"].as_str().unwrap_or(""),
                v["id"].as_str().unwrap_or(""),
                v["handle"].as_str().unwrap_or(""),
                v["handle"].as_str().unwrap_or("")
            );
            println!(
                "To give them a console: aspen mesh certify <their enroll blob> --person {}",
                v["handle"].as_str().unwrap_or("")
            );
            Ok(())
        }
        PeopleCommand::List => {
            let reg = aspen_node::people::load(data_dir);
            if reg.owner.is_none() {
                anyhow::bail!("this mesh hasn't been upgraded here (run `aspen mesh upgrade` where the root key lives)");
            }
            let certs = aspen_node::people::load_certs(data_dir);
            for p in reg.people.iter().filter(|p| p.removed_at.is_none()) {
                let held: Vec<String> = certs
                    .iter()
                    .filter(|c| c.person == p.id && c.revoked_at.is_none())
                    .map(|c| format!("{} ({})", c.name, c.kind))
                    .collect();
                println!(
                    "{:<12} {:<24} {}{}",
                    p.handle,
                    p.name,
                    if reg.owner.as_deref() == Some(p.id.as_str()) {
                        "owner · "
                    } else {
                        ""
                    },
                    if held.is_empty() {
                        "no certificates".to_string()
                    } else {
                        held.join(", ")
                    }
                );
            }
            Ok(())
        }
        PeopleCommand::Remove { handle } => {
            let (p, names) = aspen_node::people::remove(&files, &handle)?;
            println!(
                "removed {} (@person:{}); revoked {}",
                p.name,
                p.handle,
                if names.is_empty() {
                    "nothing (they held no certificates)".to_string()
                } else {
                    names.join(", ")
                }
            );
            notify_daemon_reload(data_dir);
            Ok(())
        }
    }
}

/// `aspen consoles [remove <name>]` (§5.1; closes D-5 as far as Part 2
/// needs, and D-8: a console certified for an observer).
fn roles_command(data_dir: &std::path::Path, cmd: RolesCommand) -> Result<()> {
    match cmd {
        RolesCommand::Set {
            project,
            person,
            role,
        } => {
            // The daemon signs it: it knows the projects, and spreads the
            // new list at once.
            let v = local_api_post(
                data_dir,
                "/api/mesh/roles",
                serde_json::json!({ "project": project, "person": person, "role": role }),
                30,
            )?;
            println!(
                "{} — role list {} signed (serial {}, until {})",
                v["said"].as_str().unwrap_or(""),
                v["project_name"].as_str().unwrap_or(""),
                v["serial"],
                v["until"].as_str().unwrap_or("")
            );
            Ok(())
        }
        RolesCommand::Home { project, node, off } => {
            let v = local_api_post(
                data_dir,
                "/api/mesh/roles",
                serde_json::json!({ "project": project, "home": node, "off": off }),
                30,
            )?;
            println!(
                "{} — role list {} signed (serial {})",
                v["said"].as_str().unwrap_or(""),
                v["project_name"].as_str().unwrap_or(""),
                v["serial"]
            );
            Ok(())
        }
        RolesCommand::Show { project } => {
            let path = match &project {
                Some(p) => format!("/api/mesh/roles?project={}", urlencode(p)),
                None => "/api/mesh/roles".to_owned(),
            };
            let v = local_api_get(data_dir, &path)?;
            let lists = v["lists"].as_array().cloned().unwrap_or_default();
            if lists.is_empty() {
                println!(
                    "no role lists{}: only the owner may use a project with none",
                    project.map(|p| format!(" for {p}")).unwrap_or_default()
                );
                return Ok(());
            }
            for l in lists {
                println!(
                    "{} ({}) · serial {} · until {}{}",
                    l["project_name"].as_str().unwrap_or(""),
                    l["project"].as_str().unwrap_or(""),
                    l["serial"],
                    l["until"].as_str().unwrap_or(""),
                    if l["expiring"].as_bool().unwrap_or(false) {
                        " · runs out soon: start the root node to re-issue it"
                    } else {
                        ""
                    }
                );
                println!(
                    "  {:<24} owner (the mesh's owner)",
                    v["owner"].as_str().unwrap_or("you")
                );
                for m in l["members"].as_array().cloned().unwrap_or_default() {
                    println!(
                        "  {:<24} {}",
                        m["name"].as_str().unwrap_or(""),
                        m["role"].as_str().unwrap_or("")
                    );
                }
                for h in l["service"].as_array().cloned().unwrap_or_default() {
                    println!(
                        "  {:<24} {} (node)",
                        h["name"].as_str().unwrap_or(""),
                        h["service"].as_str().unwrap_or("")
                    );
                }
            }
            Ok(())
        }
    }
}

fn consoles_command(data_dir: &std::path::Path, cmd: Option<ConsolesCommand>) -> Result<()> {
    let files = aspen_node::mesh::MeshFiles::new(data_dir);
    match cmd {
        Some(ConsolesCommand::Remove { name }) => {
            let names = aspen_node::people::remove_console(&files, &name)?;
            println!("revoked {names}; every online node drops it within 60 seconds");
            notify_daemon_reload(data_dir);
            Ok(())
        }
        None => {
            if files.load_root()?.is_none() {
                anyhow::bail!("no root key here — run this where the mesh's root key lives");
            }
            let reg = aspen_node::people::load(data_dir);
            let live = local_api_get(data_dir, "/api/mesh/people").ok();
            let consoles = aspen_node::people::consoles(data_dir);
            if consoles.is_empty() {
                println!("no consoles with a version 2 certificate yet");
            }
            for c in consoles {
                let who = reg
                    .person(&c.person)
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| "?".into());
                let seen = live
                    .as_ref()
                    .and_then(|v| v["consoles"].as_array().cloned())
                    .and_then(|a| a.into_iter().find(|x| x["name"] == c.name.as_str()))
                    .map(|x| {
                        if x["linked"].as_bool() == Some(true) {
                            "connected now".to_string()
                        } else {
                            x["last_up"]
                                .as_f64()
                                .map(|t| format!("last connected {}", relative(t)))
                                .unwrap_or_else(|| "not seen by this node".into())
                        }
                    })
                    .unwrap_or_else(|| "daemon not running".into());
                let state = if c.revoked_at.is_some() {
                    "revoked".to_string()
                } else if c.serial.is_empty() {
                    "version 1 until it connects".to_string()
                } else {
                    format!("valid until {}", fmt_day(Some(c.not_after as i64)))
                };
                println!("{:<28} {:<20} {:<26} {}", c.name, who, state, seen);
            }
            Ok(())
        }
    }
}

/// This machine's hostname as a node name.
fn default_node_name() -> String {
    aspen_node::gitstate::quiet_command("hostname") // quiet: no window
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| {
            s.trim()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "node".into())
}

fn mesh_command(data_dir: &std::path::Path, cmd: MeshCommand) -> Result<()> {
    use aspen_node::mesh::MeshFiles;
    use aspen_wire::identity;

    let files = MeshFiles::new(data_dir);
    let default_node = default_node_name;

    match cmd {
        MeshCommand::Init { mesh, node } => {
            let node_name = node.unwrap_or_else(default_node);
            let d = meshops::init(&files, &mesh, &node_name)?;
            println!("{}.", d.summary);
            println!("The root key IS the mesh: never copy it to nodes that don't certify.");
            println!(
                "\nThis node's cert blob (for `aspen mesh peers-add` on other nodes; re-print anytime with `aspen mesh export`):\n{}",
                d.artifact.unwrap_or_default()
            );
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::PeersRemove { node } => {
            let d = meshops::peers_remove(&files, &node)?;
            println!("{}", d.summary);
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::Policy { mesh, policy } => {
            let d = meshops::policy(&files, &mesh, &policy)?;
            println!("{}", d.summary);
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::Leave {
            discard_root,
            mesh: Some(m),
        } => {
            let d = meshops::leave_mesh(&files, &m)?;
            let _ = discard_root;
            println!("{}", d.summary);
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::Leave {
            discard_root,
            mesh: None,
        } => {
            let d = meshops::leave(&files, discard_root)?;
            println!("{}", d.summary);
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::Enroll { node } => {
            let node_name = node.unwrap_or_else(default_node);
            let d = meshops::enroll(&files, &node_name)?;
            println!("{}:\n{}", d.summary, d.artifact.unwrap_or_default());
            Ok(())
        }
        MeshCommand::Upgrade {
            require_v2: true, ..
        } => {
            println!("{}", aspen_node::people::require_v2(&files)?);
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::Upgrade { name, .. } => {
            let name = name
                .or_else(|| aspen_node::settings::load(data_dir).owner_name)
                .filter(|n| !n.trim().is_empty())
                .or_else(git_user_name)
                .ok_or_else(|| {
                    anyhow::anyhow!("give your name: aspen mesh upgrade --name \"Your Name\"")
                })?;
            let summary = aspen_node::people::upgrade(&files, &name)?;
            println!("{summary}");
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::Certify {
            blob,
            url,
            person,
            kind,
            replace,
        } => {
            let d = if replace {
                meshops::certify_replacing(&files, &blob, url.as_deref(), person.as_deref())?
            } else {
                meshops::certify_as(
                    &files,
                    &blob,
                    url.as_deref(),
                    kind.as_deref(),
                    person.as_deref(),
                )?
            };
            println!("{}\n\n{}", d.summary, d.artifact.unwrap_or_default());
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::Join { blob, policy } => {
            let d = meshops::join_with_policy(&files, &blob, policy.as_deref())?;
            println!("{}", d.summary);
            println!(
                "(this node's cert blob is saved — print it any time with `aspen mesh export`)"
            );
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::Reload => {
            if !notify_daemon_reload(data_dir) {
                println!("no running daemon to reload (it reads mesh files at startup).");
            }
            Ok(())
        }
        MeshCommand::Export => {
            let id = files
                .load_identity()?
                .ok_or_else(|| anyhow::anyhow!("no identity on this node"))?;
            let cert = id
                .cert
                .ok_or_else(|| anyhow::anyhow!("this node is not certified yet"))?;
            println!("{}", identity::to_blob("cert", &cert)?);
            Ok(())
        }
        MeshCommand::PeersAdd { blob, url } => {
            let d = meshops::peers_add(&files, &blob, url.as_deref())?;
            println!("{}", d.summary);
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::RootPubkey => {
            let mesh = files
                .load_mesh()?
                .ok_or_else(|| anyhow::anyhow!("this node has not joined a mesh"))?;
            println!("{}", aspen_wire::b64::encode(&mesh.root_public));
            Ok(())
        }
        MeshCommand::Relay { url, remove, first } => {
            let d = meshops::relay_with_order(&files, url.as_deref(), remove, first)?;
            println!("{}", d.summary);
            notify_daemon_reload(data_dir);
            Ok(())
        }
        MeshCommand::Apply { yes } => {
            use aspen_node::pending;
            let q = pending::load(data_dir);
            if q.proposals.is_empty() {
                println!(
                    "nothing queued (the console queues mesh changes here; see the Mesh page)."
                );
                return Ok(());
            }
            println!(
                "{} queued mesh change(s) from the console:",
                q.proposals.len()
            );
            let mut any = false;
            for p in &q.proposals {
                let g = |k: &str| p.args.get(k).and_then(|v| v.as_str()).map(str::to_owned);
                let describe = match p.kind.as_str() {
                    "enroll" => format!(
                        "enroll this node as '{}'",
                        g("node").unwrap_or_else(&default_node)
                    ),
                    "certify" => format!(
                        "certify the enroll blob ({}…){}",
                        g("blob")
                            .map(|b| b.chars().take(24).collect::<String>())
                            .unwrap_or_default(),
                        g("url")
                            .map(|u| format!(" with dial URL {u}"))
                            .unwrap_or_default()
                    ),
                    "join" => format!(
                        "join with the bundle ({}…)",
                        g("blob")
                            .map(|b| b.chars().take(24).collect::<String>())
                            .unwrap_or_default()
                    ),
                    "peers_add" => format!(
                        "register a peer{}",
                        g("url")
                            .map(|u| format!(" dialing {u}"))
                            .unwrap_or_default()
                    ),
                    "relay" => match g("url") {
                        Some(u) if p.args.get("remove").and_then(|b| b.as_bool()) == Some(true) => {
                            format!("remove relay {u}")
                        }
                        Some(u) if p.args.get("first").and_then(|b| b.as_bool()) == Some(true) => {
                            format!("prefer relay {u} (first in the list)")
                        }
                        Some(u) => format!("add relay {u}"),
                        None => "clear all relays".into(),
                    },
                    "init" => format!(
                        "CREATE mesh '{}' here as node '{}' (mints the root key on this machine)",
                        g("mesh").unwrap_or_default(),
                        g("node").unwrap_or_else(&default_node)
                    ),
                    "peers_remove" => format!("forget peer '{}'", g("node").unwrap_or_default()),
                    "leave" => format!(
                        "LEAVE the mesh{}",
                        if p.args.get("discard_root").and_then(|b| b.as_bool()) == Some(true) {
                            " and DISCARD THE ROOT KEY (ends the mesh)"
                        } else {
                            ""
                        }
                    ),
                    other => format!("unknown kind {other}"),
                };
                println!(
                    "\n  [{}] {} — queued {}",
                    p.id,
                    describe,
                    relative(p.created_at)
                );
                if !yes {
                    print!("  apply? [y/N] ");
                    std::io::stdout().flush().ok();
                    let mut line = String::new();
                    std::io::stdin().read_line(&mut line).ok();
                    if !matches!(line.trim(), "y" | "Y" | "yes") {
                        println!(
                            "  skipped (still queued; withdraw it in the console or apply later)"
                        );
                        continue;
                    }
                }
                let result = match p.kind.as_str() {
                    "enroll" => meshops::enroll(&files, &g("node").unwrap_or_else(&default_node)),
                    "certify" => meshops::certify(
                        &files,
                        &g("blob").unwrap_or_default(),
                        g("url").as_deref(),
                    ),
                    "join" => meshops::join(&files, &g("blob").unwrap_or_default()),
                    "peers_add" => meshops::peers_add(
                        &files,
                        &g("blob").unwrap_or_default(),
                        g("url").as_deref(),
                    ),
                    "relay" => meshops::relay_with_order(
                        &files,
                        g("url").as_deref(),
                        p.args.get("remove").and_then(|b| b.as_bool()) == Some(true),
                        p.args.get("first").and_then(|b| b.as_bool()) == Some(true),
                    ),
                    "init" => meshops::init(
                        &files,
                        &g("mesh").unwrap_or_default(),
                        &g("node").unwrap_or_else(&default_node),
                    ),
                    "peers_remove" => meshops::peers_remove(&files, &g("node").unwrap_or_default()),
                    "leave" => meshops::leave(
                        &files,
                        p.args.get("discard_root").and_then(|b| b.as_bool()) == Some(true),
                    ),
                    other => Err(anyhow::anyhow!("unknown proposal kind {other}")),
                };
                match result {
                    Ok(d) => {
                        println!("  ✓ {}", d.summary);
                        if let Some(a) = &d.artifact {
                            println!("  artifact (also shown in the console):\n  {a}");
                        }
                        pending::settle(data_dir, &p.id, true, d.summary, d.artifact)?;
                        any = true;
                    }
                    Err(e) => {
                        println!("  ✗ {e:#}");
                        pending::settle(data_dir, &p.id, false, format!("{e:#}"), None)?;
                    }
                }
            }
            if any {
                notify_daemon_reload(data_dir);
            }
            Ok(())
        }
        MeshCommand::Status => {
            match (files.load_identity()?, files.load_mesh()?) {
                (Some(id), Some(mesh)) => {
                    println!(
                        "mesh '{}' — this node: '{}' ({})",
                        mesh.mesh,
                        id.node,
                        if id.cert.is_some() {
                            "certified"
                        } else {
                            "NOT certified"
                        }
                    );
                    if files.load_root()?.is_some() {
                        println!("root key: PRESENT on this node");
                    }
                    if let Some(u) = &mesh.relay {
                        println!("relay: {u}");
                    }
                    let peers = files.verified_peers()?;
                    if peers.is_empty() {
                        println!("peers: none");
                    }
                    for p in peers {
                        println!(
                            "  peer '{}'{}",
                            p.cert.node,
                            p.url
                                .map(|u| format!(" — dials {u}"))
                                .unwrap_or_else(|| " — inbound only (this peer dials us)".into())
                        );
                    }
                    for m in files.load_extra_meshes()? {
                        println!(
                            "also in mesh '{}' (policy {}): {} peer(s){}",
                            m.mesh,
                            m.policy_or("observe"),
                            m.peers.len(),
                            if m.relay_urls().is_empty() {
                                String::new()
                            } else {
                                format!(", relays {}", m.relay_urls().join(", "))
                            }
                        );
                        for p in &m.peers {
                            println!(
                                "  peer '{}'{}",
                                p.cert.node,
                                p.url
                                    .as_deref()
                                    .map(|u| format!(" — dials {u}"))
                                    .unwrap_or_default()
                            );
                        }
                    }
                }
                (Some(id), None) => println!(
                    "identity '{}' exists but no mesh joined (enrolled, awaiting join?)",
                    id.node
                ),
                _ => println!("no mesh membership on this node (see `aspen mesh init` / `enroll`)"),
            }
            Ok(())
        }
    }
}

fn bus_log(data_dir: &std::path::Path, lines: i64) -> Result<()> {
    let store = aspen_node::BusStore::open(&aspen_node::store::bus_db(
        data_dir,
        &aspen_node::store::db_dir(data_dir),
    )?)?;
    let rows = store.log(lines)?;
    if rows.is_empty() {
        println!("(no messages)");
        return Ok(());
    }
    for m in rows {
        let state = if m.ingested_at.is_some() {
            format!("ingested via {}", m.delivered_via.as_deref().unwrap_or("?"))
        } else if m.delivered_at.is_some() {
            format!(
                "delivered via {}",
                m.delivered_via.as_deref().unwrap_or("?")
            )
        } else {
            "pending".into()
        };
        let mark = match m.urgency.as_str() {
            "gating" => "!",
            "notice" => "~",
            _ => " ",
        };
        println!(
            "{:>4} {mark} @{} → {}  [{state}]{}{}",
            m.id,
            m.sender,
            m.to_display,
            m.thread
                .as_deref()
                .map(|t| format!("  (t:{t})"))
                .unwrap_or_default(),
            m.record_ref
                .as_deref()
                .map(|r| format!("  rec:{r}"))
                .unwrap_or_default(),
        );
        let snippet: String = m.body.split_whitespace().collect::<Vec<_>>().join(" ");
        let snippet: String = snippet.chars().take(100).collect();
        println!("       {snippet}");
    }
    Ok(())
}

async fn dev_oneshot(
    node: &Node,
    name: String,
    repo: PathBuf,
    prompt: String,
    allow_all: bool,
    model: Option<String>,
    resume: Option<String>,
) -> Result<()> {
    let opts = SpawnOpts {
        allow_all,
        model,
        resume,
        ..Default::default()
    };
    eprintln!("[aspen] spawning @{name}…");
    node.spawn_agent(&name, repo, opts).await?;
    let mut events = node.subscribe(&name).expect("just spawned");
    node.send_operator_message(&name, prompt).await?;

    while let Ok(ev) = events.recv().await {
        if render_event(&name, &ev, false) {
            break;
        }
    }
    node.shutdown_agent(&name).await.ok();
    drain_until_exit(&name, node).await;
    eprintln!("[aspen] session closed");
    Ok(())
}

async fn dev_chat(
    node: &Node,
    name: String,
    repo: PathBuf,
    allow_all: bool,
    model: Option<String>,
    resume: Option<String>,
) -> Result<()> {
    let opts = SpawnOpts {
        allow_all,
        model,
        resume,
        ..Default::default()
    };
    eprintln!("[aspen] spawning @{name}… (/quit to exit, /int to interrupt)");
    node.spawn_agent(&name, repo, opts).await?;
    let mut events = node.subscribe(&name).expect("just spawned");
    eprintln!("[aspen] ready.");

    {
        let name = name.clone();
        tokio::spawn(async move {
            while let Ok(ev) = events.recv().await {
                render_event(&name, &ev, false);
                if matches!(ev, SessionEvent::Exited { .. }) {
                    break;
                }
            }
        });
    }

    let stdin = std::io::stdin();
    loop {
        let mut line = String::new();
        if stdin.read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim_end().to_owned();
        match line.as_str() {
            "" => continue,
            "/quit" => break,
            "/int" => {
                node.interrupt(&name).await.ok();
            }
            _ => {
                node.send_operator_message(&name, line).await?;
            }
        }
    }
    node.shutdown_agent(&name).await.ok();
    Ok(())
}

/// Two agents, one repo, a full round trip over the bus:
/// operator → @ping → bus → @pong → bus → @ping.
async fn dev_duo(node: &Node, repo: PathBuf, model: Option<String>, timeout_s: u64) -> Result<()> {
    let ping_opts = SpawnOpts {
        model: model.clone(),
        charter: Some(
            "You are demonstrating the aspen bus. When the operator kicks you off: send @pong \
             one short question you are genuinely curious about, via bus_send (urgency normal), \
             then END YOUR TURN — the reply cannot arrive while you hold the turn. When a \
             [aspen bus] message from @pong arrives, thank them briefly via bus_send, then say \
             ROUNDTRIP-COMPLETE followed by a one-line summary of the exchange."
                .into(),
        ),
        ..Default::default()
    };
    let pong_opts = SpawnOpts {
        model,
        charter: Some(
            "When an [aspen bus] message from a peer arrives, answer it briefly and helpfully \
             via bus_send back to the sender (urgency normal), then end your turn."
                .into(),
        ),
        ..Default::default()
    };

    eprintln!("[aspen] spawning @ping and @pong…");
    node.spawn_agent("ping", repo.clone(), ping_opts).await?;
    node.spawn_agent("pong", repo, pong_opts).await?;
    let mut ping_ev = node.subscribe("ping").expect("spawned");
    let mut pong_ev = node.subscribe("pong").expect("spawned");
    eprintln!("[aspen] both up; kicking off @ping\n");

    node.send_operator_message(
        "ping",
        "Kick off the demonstration now: message @pong per your charter, then end your turn."
            .into(),
    )
    .await?;

    // Completion is judged from the STORE, never from prose: the round trip
    // is done when a reply from @pong has actually been delivered into
    // @ping's session and @ping has finished the turn that received it.
    // (A text sentinel fired falsely on first run — the model *mentioned*
    // the sentinel while planning to say it later.)
    let store = node.inner.store.clone();
    let round_trip_done = move || -> bool {
        store.log(100).is_ok_and(|rows| {
            rows.iter()
                .any(|m| m.sender == "pong" && m.recipient == "ping" && m.delivered_at.is_some())
        })
    };
    let watch = async {
        loop {
            let ev = tokio::select! {
                ev = ping_ev.recv() => ev.map(|e| ("ping", e)),
                ev = pong_ev.recv() => ev.map(|e| ("pong", e)),
            };
            let Ok((who, ev)) = ev else { continue };
            render_event(who, &ev, true);
            if who == "ping" && matches!(ev, SessionEvent::TurnEnded { .. }) && round_trip_done() {
                break;
            }
        }
    };
    let timed_out = tokio::time::timeout(std::time::Duration::from_secs(timeout_s), watch)
        .await
        .is_err();

    eprintln!("\n[aspen] shutting both down…");
    node.shutdown_agent("ping").await.ok();
    node.shutdown_agent("pong").await.ok();
    drain_until_exit("ping", node).await;
    drain_until_exit("pong", node).await;

    println!("\n=== bus trail ===");
    for m in node.inner.store.log(20)? {
        let state = if m.ingested_at.is_some() {
            "ingested"
        } else if m.delivered_at.is_some() {
            "delivered"
        } else {
            "pending"
        };
        println!(
            "#{} @{} → {} ({}) [{}] {:?}",
            m.id, m.sender, m.to_display, m.urgency, state, m.body
        );
    }
    if timed_out {
        anyhow::bail!("duo round trip did not complete within {timeout_s}s");
    }
    println!("\n[aspen] duo round trip COMPLETE");
    Ok(())
}

async fn drain_until_exit(name: &str, node: &Node) {
    if let Some(mut rx) = node.subscribe(name) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(8), async {
            while let Ok(ev) = rx.recv().await {
                if matches!(ev, SessionEvent::Exited { .. }) {
                    break;
                }
            }
        })
        .await;
    }
}

/// Print one event for terminal consumption. Returns true on turn end.
fn render_event(name: &str, ev: &SessionEvent, prefix: bool) -> bool {
    let mut out = std::io::stdout().lock();
    let tag = if prefix {
        format!("{name:>5} | ")
    } else {
        String::new()
    };
    match ev {
        SessionEvent::TextDelta { text, thinking } => {
            if !thinking {
                if prefix {
                    // In multiplexed mode, buffer-free line tagging: print
                    // deltas raw; turn boundaries re-anchor the columns.
                    let _ = write!(out, "{text}");
                } else {
                    let _ = write!(out, "{text}");
                }
                let _ = out.flush();
            }
        }
        SessionEvent::ToolUse { tool_name, .. } => {
            let _ = writeln!(out, "\n{tag}[tool] {tool_name}");
        }
        SessionEvent::PermissionSettled {
            tool_name, allowed, ..
        } => {
            let _ = writeln!(
                out,
                "{tag}[perm] {tool_name}: {}",
                if *allowed { "allowed" } else { "denied" }
            );
        }
        SessionEvent::RuntimeInit {
            session_id, model, ..
        } => {
            let _ = writeln!(
                out,
                "{tag}[init] {session_id} ({})",
                model.as_deref().unwrap_or("?")
            );
        }
        SessionEvent::TurnEnded {
            subtype,
            total_cost_usd,
            ..
        } => {
            let _ = writeln!(
                out,
                "\n{tag}[turn end] {subtype} (session total ${:.4})",
                total_cost_usd.unwrap_or(0.0)
            );
            return true;
        }
        SessionEvent::Exited { code } => {
            let _ = writeln!(out, "{tag}[exit] {code:?}");
        }
        _ => {}
    }
    false
}

/// `aspen dev fake-runtime` (tests only): one JSON line in, behavior out.
/// `{"say":x}` → `{"type":"echo","say":x}`; `{"ask":id}` → a
/// `control_request` with that id; `{"later":x,"ms":n}` → the echo after n
/// ms; `{"exit":code,"ms":n}` → exits after n ms.
fn fake_runtime() -> Result<()> {
    use std::io::{BufRead, Write};
    let out = std::sync::Arc::new(std::sync::Mutex::new(std::io::stdout()));
    let say = |out: &std::sync::Arc<std::sync::Mutex<std::io::Stdout>>, v: serde_json::Value| {
        let mut o = out.lock().unwrap();
        let _ = writeln!(o, "{v}");
        let _ = o.flush();
    };
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let ms = v.get("ms").and_then(|m| m.as_u64()).unwrap_or(0);
        if let Some(x) = v.get("say") {
            say(&out, serde_json::json!({ "type": "echo", "say": x }));
        } else if let Some(id) = v.get("ask") {
            say(
                &out,
                serde_json::json!({ "type": "control_request", "request_id": id, "request": { "subtype": "can_use_tool" } }),
            );
        } else if let Some(x) = v.get("later").cloned() {
            let out = out.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                say(&out, serde_json::json!({ "type": "echo", "say": x }));
            });
        } else if let Some(code) = v.get("exit").and_then(|c| c.as_i64()) {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                std::process::exit(code as i32);
            });
        } else if v.get("type").and_then(|t| t.as_str()) == Some("control_response") {
            say(
                &out,
                serde_json::json!({ "type": "echo", "answered": v.pointer("/response/request_id") }),
            );
        }
    }
    Ok(())
}
