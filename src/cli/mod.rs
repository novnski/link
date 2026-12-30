pub(crate) mod clients;
pub mod daemon;
mod desktop;
pub(crate) mod gateway;
pub(crate) mod installation;
#[cfg(target_os = "macos")]
mod launchd;
pub(crate) mod remotes;
pub(crate) mod skills;
pub(crate) mod sync;

use crate::config::{ApprovalMode, Config};
use crate::connectors::McpConnectorConfig;
use crate::db::SourceFile;
use crate::engine::{LinkEngine, ResumeResponse};
use crate::http;
use crate::mcp::stdio;
use crate::tui;
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

/// Persist Homebrew's stable opt path only when it points at this exact binary.
/// Never search PATH for a replacement executable for a login job or MCP client.
fn installed_executable() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    #[cfg(unix)]
    {
        let real = exe.canonicalize()?;
        // <prefix>/Cellar/link/<version>/bin/mlink
        if let Some(prefix) = real.ancestors().nth(5)
            && let Ok(relative) = real.strip_prefix(prefix.join("Cellar/link"))
            && relative.components().count() == 3
            && relative.ends_with("bin/mlink")
        {
            let stable = prefix.join("opt/link/bin/mlink");
            if stable.canonicalize().is_ok_and(|path| path == real) {
                return Ok(stable);
            }
        }
    }
    Ok(exe)
}

#[derive(Parser, Debug)]
#[command(name = "mlink", version, about)]
pub struct Cli {
    #[arg(long,global=true,value_parser=["file","os","auto"])]
    pub key_storage: Option<String>,
    /// Connect to a running Link server URL instead of operating locally
    #[arg(long, global = true, env = "LINK_SERVER")]
    pub server: Option<String>,
    /// Select a paired HTTPS gateway by name or local for this machine
    #[arg(long,global=true,conflicts_with_all=["server","standalone"])]
    pub remote: Option<String>,

    /// Data directory (SQLite DB, keys.json, app DBs)
    #[arg(long, global = true, env = "LINK_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    /// Run directly in-process without contacting a background daemon
    #[arg(long, global = true, default_value_t = false)]
    pub standalone: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Export, review, install or pin a private team package
    Packages(crate::packages::Command),
    /// Inspect or manage shared budgets and opt-in redacted traces
    Limits(crate::limits::Command),
    /// Initialize or verify a persistent gateway on the private host
    Installation {
        #[command(subcommand)]
        action: installation::Action,
    },
    /// Encrypt, inspect, verify or recover a local gateway installation
    Backup {
        #[command(subcommand)]
        action: crate::backup::Action,
    },
    /// Pair and manage local references to shared gateways
    Remote {
        #[command(subcommand)]
        action: remotes::Action,
    },
    /// Enroll, inspect and revoke members and devices
    Workspace(crate::workspace::Command),
    /// Manage authenticated webhook triggers and scoped deliveries
    Events {
        #[arg(long)]
        file: String,
    },
    /// Define, schedule, review or reconcile a durable workflow on this host
    Workflow {
        #[arg(long)]
        file: String,
    },
    /// Preview or confirm a directory invitation or SCIM User snapshot
    Directory {
        #[arg(long)]
        file: String,
    },
    /// Set an account binding or service schedule from a protected JSON file or stdin
    Binding {
        #[arg(long)]
        file: String,
    },
    /// Manage independent tool and skill grants, or preview a device decision
    Policy(crate::policy::Command),
    /// Export bounded, redacted workspace audit events
    Audit(crate::audit::Export),
    /// Generate a short-lived browser sign-in code
    BrowserLogin,
    /// Stage a connection change for independent human review
    Proposal {
        #[arg(long)]
        file: String,
    },
    Keys {
        #[arg(value_parser=["status","migrate-to-keychain","export-to-file"])]
        action: String,
        #[arg(long)]
        keep_file: bool,
    },
    Clients,
    Connect {
        #[arg(long = "client", value_delimiter = ',')]
        clients: Vec<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long,default_value="stdio",value_parser=["stdio","http"])]
        transport: String,
        #[command(flatten)]
        setup: clients::Setup,
    },
    Disconnect {
        clients: Vec<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        dry_run: bool,
    },
    #[cfg(unix)]
    #[command(hide = true)]
    TerminalJob {
        socket: PathBuf,
    },
    /// Import an existing single-user Executor profile into Link's encrypted store.
    ImportExecutor {
        #[arg(long)]
        from: PathBuf,
        #[arg(long)]
        helpers: Option<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Discover an HTTP MCP URL or use a private connection file.
    Connection {
        #[arg(value_parser=["add","edit","remove","review"])]
        action: String,
        slug: String,
        #[arg(long, conflicts_with = "file")]
        url: Option<String>,
        #[arg(long, requires = "url")]
        dry_run: bool,
        #[arg(long, requires = "url")]
        register: bool,
        #[arg(long, requires = "url")]
        authorize: bool,
        #[arg(long, requires = "url")]
        registration_file: Option<PathBuf>,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        confirm: Option<String>,
    },
    /// Manage isolated MCP profiles and rotate scoped access tokens.
    Profiles {
        #[arg(value_parser=["list","create","edit","delete","rotate-token"])]
        action: String,
        slug: Option<String>,
        #[arg(long, value_delimiter = ',')]
        allow: Option<Vec<String>>,
        #[arg(long = "allow-skill", value_delimiter = ',')]
        allow_skills: Option<Vec<String>>,
        #[arg(long,num_args=0..=1,default_missing_value="true")]
        read_only: Option<bool>,
        #[arg(long)]
        tool_mode: Option<String>,
        #[arg(long)]
        max_result_bytes: Option<usize>,
    },
    /// List saved MCP connections on the live gateway.
    Connections,
    /// Change a full tool path or connection address. Omit the action to inspect.
    Access {
        target: String,
        #[arg(value_parser=["approve","ask","block","inherit"])]
        action: Option<String>,
    },
    /// Fetch the current tool list for one connection, retaining its access rules.
    Refresh {
        connection: String,
    },
    /// Open the installed GPUI desktop client.
    Desktop {
        /// Internal desktop stdio projection. Requires an explicit target.
        #[arg(long, hide = true)]
        request: bool,
    },
    /// Inspect or renew downstream credentials on the running gateway.
    Auth {
        #[command(subcommand)]
        action: gateway::AuthAction,
    },
    /// Name and access level of the active gateway.
    Whoami,

    /// Open the interactive keyboard TUI dashboard
    #[command(alias = "ui")]
    Tui,

    /// Run the Link MCP + HTTP server in the foreground (local or server deployment)
    Serve(ServerOptions),

    /// Manage the background Link daemon
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },

    /// Serve MCP over stdio (for Claude Code, Codex, Cursor, etc.)
    Mcp {
        /// Combine a paired remote with a read-only profile on this machine
        #[arg(long)]
        with_local: Option<String>,
        /// One-use, content- and destination-bound permission for link_transfer
        #[arg(long, requires = "with_local")]
        transfer_grant: Option<PathBuf>,
        /// Opt in to managed skill updates using a previously approved directory
        #[arg(long)]
        sync_skills: Option<PathBuf>,
        /// Leave an idle host asleep. Check approved updates on ordinary requests only.
        #[arg(long, requires = "sync_skills")]
        sync_on_request: bool,
        #[arg(long,value_parser=["native","model"],default_value="model")]
        elicitation_mode: String,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long,value_parser=["codemode","per-app","direct"])]
        tool_mode: Option<String>,
    },

    /// Search tools across all apps (prints JSON)
    Search {
        /// Query words to match tool paths, descriptions, inputs, and labels
        query: Option<String>,
        /// Filter by app slug or sub-namespace (e.g. github or link.apps)
        #[arg(long)]
        namespace: Option<String>,
        /// Maximum items to return (default 10)
        #[arg(long)]
        limit: Option<usize>,
        /// Pagination offset from a previous page's next.offset
        #[arg(long)]
        offset: Option<usize>,
    },

    /// Show full descriptions and TypeScript signatures for exact tool paths
    Describe {
        /// Exact tool paths from `mlink search` (1..=20)
        #[arg(required = true)]
        paths: Vec<String>,
    },

    /// Call one tool (or a JSON array of calls) directly
    Call {
        /// Exact tool path (e.g. tools.link.apps.list). Omit when passing an array of calls via --input-file
        path: Option<String>,
        /// JSON input object (default: {})
        #[arg(long)]
        input: Option<String>,
        /// Read input JSON from a file, or '-' for stdin
        #[arg(long)]
        input_file: Option<String>,
    },

    /// Execute a JavaScript code-mode program over your Link apps
    Execute {
        /// JavaScript program body
        #[arg(long)]
        code: Option<String>,
        /// Read JavaScript program from a file, or '-' for stdin
        #[arg(long)]
        file: Option<String>,
    },

    /// Continue a paused approval or input request (apr_... or elc_...)
    Resume {
        /// Pending requestId
        request_id: String,
        /// Decision: accept, decline, or cancel
        #[arg(long, default_value = "accept")]
        action: String,
        /// Optional JSON form fields for accept
        #[arg(long)]
        content: Option<String>,
        /// Read form fields JSON from file or '-' for stdin
        #[arg(long)]
        content_file: Option<String>,
    },

    /// List or read skills shipped by Link and installed apps
    Skills {
        #[command(subcommand)]
        action: Option<SkillAction>,
        /// App slug (e.g. link)
        #[arg(long)]
        app: Option<String>,
        /// Skill name (requires --app)
        #[arg(long)]
        name: Option<String>,
        /// Specific reference file inside the skill (requires --app and --name)
        #[arg(long)]
        file: Option<String>,
    },

    /// Create, deploy, inspect, rollback, copy, delete, and import apps
    Apps {
        #[command(subcommand)]
        action: AppsAction,
    },

    /// Manage encrypted downstream service accounts and app account links
    Accounts {
        #[command(subcommand)]
        action: AccountsAction,
    },

    /// List or decide pending approvals/elicitations
    Approvals {
        #[command(subcommand)]
        action: ApprovalsAction,
    },

    /// Show recent tool call activity
    Activity {
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },

    /// List app background schedules
    Schedules {
        #[arg(long)]
        app: Option<String>,
    },

    /// Show Link status, live RSS memory usage, and counts
    Status,
}

#[derive(Subcommand, Debug)]
pub enum SkillAction {
    /// Propose an exact Git skill tree for independent publication review
    ImportGit(crate::packages::GitImport),
    /// Preview, install or check a managed skill directory from a paired gateway
    Sync(sync::Options),
    /// Watch a previously approved managed skill directory
    Watch(sync::watch::Options),
    /// Conditionally publish a directory to the active server
    Push {
        path: PathBuf,
        #[arg(long, conflicts_with = "if_match")]
        create: bool,
        #[arg(long)]
        if_match: Option<String>,
    },
    /// Download a verified skill to a new directory
    Pull {
        name: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        revision: Option<String>,
    },
    Status {
        path: PathBuf,
    },
    Diff {
        path: PathBuf,
    },
    /// Publish a standalone SKILL.md directory
    Import {
        path: PathBuf,
        #[arg(long)]
        if_match: Option<String>,
    },
    Show {
        name: String,
        #[arg(long)]
        version: Option<u64>,
    },
    Search {
        #[arg(default_value = "")]
        query: String,
    },
    History {
        name: String,
    },
    Rollback {
        name: String,
        version: u64,
        #[arg(long)]
        if_match: String,
    },
    Delete {
        name: String,
        #[arg(long)]
        if_match: String,
    },
}
impl SkillAction {
    fn request(self) -> Result<crate::skill_registry::Request, String> {
        use crate::skill_registry::{self, Request as R};
        Ok(match self {
            Self::ImportGit(_)
            | Self::Watch(_)
            | Self::Sync(_)
            | Self::Push { .. }
            | Self::Pull { .. }
            | Self::Status { .. }
            | Self::Diff { .. } => {
                return Err("Use a running gateway to synchronize files".into());
            }
            Self::Import { path, if_match } => return skill_registry::directory(&path, if_match),
            Self::Show { name, version } => R::Show { name, version },
            Self::Search { query } => R::Search { query },
            Self::History { name } => R::History { name },
            Self::Rollback {
                name,
                version,
                if_match,
            } => R::Rollback {
                name,
                version,
                expected: if_match,
            },
            Self::Delete { name, if_match } => R::Delete {
                name,
                expected: if_match,
            },
        })
    }
}

#[derive(clap::Args, Debug)]
pub struct ServerOptions {
    /// Bind host (use 0.0.0.0 for remote/server deployments)
    #[arg(long, env = "LINK_BIND")]
    bind: Option<String>,
    /// Listen port
    #[arg(long, env = "LINK_PORT")]
    port: Option<u16>,
    /// Approval handling mode: model or automatic
    #[arg(long, env = "LINK_APPROVALS")]
    approvals: Option<ApprovalMode>,
}

impl ServerOptions {
    fn apply(self, config: &mut Config) {
        if let Some(host) = self.bind {
            config.host = host;
        }
        if let Some(port) = self.port {
            config.port = port;
        }
        if let Some(mode) = self.approvals {
            config.approval_mode = mode;
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum ServiceAction {
    #[cfg(target_os = "macos")]
    /// Install and start a per-profile macOS user agent on loopback.
    Install {
        #[arg(long, default_value_t = 4312)]
        port: u16,
    },
    #[cfg(target_os = "macos")]
    /// Stop and unregister Link, preserving the profile and credentials.
    Uninstall,
    /// Start the background daemon
    Start(ServerOptions),
    /// Stop the background daemon
    Stop,
    /// Restart the background daemon on its previous endpoint unless overridden.
    Restart {
        #[arg(long)]
        bind: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long, env = "LINK_APPROVALS")]
        approvals: Option<ApprovalMode>,
    },
    /// Show background daemon status
    Status,
}

#[derive(Subcommand, Debug)]
pub enum AppsAction {
    /// List all apps
    List,
    /// Get details for one app
    Get {
        #[arg(long)]
        app: String,
    },
    /// Create a TypeScript/JavaScript app from a directory or JSON file
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        slug: Option<String>,
        /// Directory of source files or JSON file of [{path, content}]
        #[arg(long)]
        files: PathBuf,
        /// Skip immediate deploy (create undeployed app)
        #[arg(long, default_value_t = false)]
        no_deploy: bool,
    },
    /// Print or export an app's working source files
    Source {
        #[arg(long)]
        app: String,
        /// Optional directory to write source files into
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Save a new source snapshot commit without deploying
    Commit {
        #[arg(long)]
        app: String,
        #[arg(long)]
        files: PathBuf,
        #[arg(long, default_value = "Update source")]
        message: String,
        #[arg(long)]
        expected: Option<String>,
    },
    /// Build and activate a commit or source directory
    Deploy {
        #[arg(long)]
        app: String,
        #[arg(long)]
        commit: Option<String>,
        #[arg(long)]
        files: Option<PathBuf>,
        #[arg(long, default_value = "Deploy")]
        message: String,
    },
    /// Activate a previous deployment ID (dpl_...)
    Rollback {
        #[arg(long)]
        app: String,
        #[arg(long)]
        deployment: String,
    },
    /// List commit and deployment history
    History {
        #[arg(long)]
        app: String,
    },
    /// Copy an app into a new independent app
    Copy {
        #[arg(long)]
        app: String,
        #[arg(long)]
        name: String,
    },
    /// Delete an app
    Delete {
        #[arg(long)]
        app: String,
    },
    /// Import a remote HTTP or local stdio MCP server as an app
    ImportMcp {
        #[arg(long)]
        name: String,
        #[arg(long)]
        slug: Option<String>,
        /// Remote Streamable HTTP MCP URL
        #[arg(long)]
        url: Option<String>,
        /// Local stdio MCP command
        #[arg(long)]
        command: Option<String>,
        /// Arguments for stdio MCP command
        #[arg(long = "arg")]
        args: Vec<String>,
        #[arg(long = "allow-read", conflicts_with = "unscoped")]
        allow_read: Vec<PathBuf>,
        #[arg(long = "allow-write", conflicts_with = "unscoped")]
        allow_write: Vec<PathBuf>,
        #[arg(long, conflicts_with = "unscoped")]
        no_network: bool,
        #[arg(long)]
        unscoped: bool,
        /// Custom headers in 'Key: Value' format (repeatable)
        #[arg(long = "header")]
        headers: Vec<String>,
    },
    /// Import an OpenAPI 3.x spec (JSON/YAML file or URL) as an app
    ImportOpenapi {
        #[arg(long)]
        name: String,
        #[arg(long)]
        slug: Option<String>,
        /// Path to local OpenAPI JSON/YAML file
        #[arg(long)]
        spec_file: Option<PathBuf>,
        /// URL to fetch OpenAPI JSON/YAML spec
        #[arg(long)]
        spec_url: Option<String>,
        /// Override base URL (servers[0].url)
        #[arg(long)]
        base_url: Option<String>,
        /// Header for a linked account token (defaults to Authorization)
        #[arg(long)]
        auth_header: Option<String>,
        /// Text placed before a linked token, including any trailing space
        #[arg(long)]
        auth_prefix: Option<String>,
        /// Default headers in 'Key: Value' format (repeatable)
        #[arg(long = "header")]
        headers: Vec<String>,
    },
    /// Introspect and import a GraphQL endpoint as an app
    ImportGraphql {
        #[arg(long)]
        name: String,
        #[arg(long)]
        slug: Option<String>,
        #[arg(long)]
        endpoint: String,
        #[arg(long = "header")]
        headers: Vec<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum AccountsAction {
    /// List saved encrypted accounts (credentials are never printed)
    List {
        #[arg(long)]
        provider: Option<String>,
    },
    /// Save an encrypted downstream service account
    Add {
        /// Provider ID (prv_...) or custom name
        #[arg(long)]
        provider: String,
        #[arg(long, default_value = "apiKey")]
        method: String,
        #[arg(long)]
        label: String,
        /// Credentials JSON object (or use --fields-file -)
        #[arg(long)]
        fields: Option<String>,
        /// Read credentials JSON from file or '-' for stdin
        #[arg(long)]
        fields_file: Option<String>,
        /// Allowed host patterns (repeatable, e.g. --host api.github.com)
        #[arg(long = "host")]
        hosts: Vec<String>,
    },
    /// Link a saved account to an app requirement slot
    Link {
        #[arg(long)]
        app: String,
        #[arg(long, default_value = "user")]
        scope: String,
        #[arg(long)]
        requirement: String,
        #[arg(long)]
        account: String,
    },
    /// Unlink an account from an app requirement slot
    Unlink {
        #[arg(long)]
        app: String,
        #[arg(long, default_value = "user")]
        scope: String,
        #[arg(long)]
        requirement: String,
        #[arg(long)]
        account: String,
    },
    /// Delete a saved account
    Delete {
        #[arg(long)]
        account: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum ApprovalsAction {
    Grants {
        #[arg(value_parser=["list","clear","clear-all"],default_value="list")]
        action: String,
    },
    /// List pending approvals and input requests
    List,
    /// Answer a pending approval or elicitation
    Decide {
        #[arg(long,default_value="once",value_parser=["once","session","always"])]
        scope: String,
        request_id: String,
        /// accept, decline, or cancel
        action: String,
        #[arg(long)]
        content: Option<String>,
    },
}

pub async fn run(mut cli: Cli) -> Result<(), String> {
    let mut config = Config::load();
    if let Some(dir) = cli.data_dir {
        config.data_dir = dir;
    }

    if let Some(mode) = cli.key_storage {
        config.key_storage = mode;
    }
    config.load_profile_options()?;
    // Default command when invoked as bare `mlink`
    let mut command = match cli.command {
        Some(c) => c,
        None => {
            if std::io::stdout().is_terminal() && std::io::stdin().is_terminal() {
                Commands::Tui
            } else {
                Commands::Status
            }
        }
    };

    if let Commands::Installation { action } = command {
        if cli.remote.is_some() || cli.server.is_some() {
            return Err("Use installation on the private gateway host".into());
        }
        print_json(&installation::run(&config, action).await?);
        return Ok(());
    }
    if let Commands::Backup { action } = command {
        if cli.remote.is_some() || cli.server.is_some() {
            return Err("Use backup on the local installation".into());
        }
        print_json(&crate::backup::run(&config, action)?);
        return Ok(());
    }
    installation::check(&config)?;
    if let Commands::Remote { action } = command {
        if cli.remote.is_some() || cli.server.is_some() || cli.standalone {
            return Err("Configure remotes without target overrides".into());
        }
        print_json(&remotes::manage(&config, action).await?);
        return Ok(());
    }
    if let Commands::Desktop { request } = command {
        if cli.standalone || cli.server.is_some() {
            return Err("Use --remote NAME or a local desktop".into());
        }
        return desktop::start(&config, cli.remote.as_deref(), request).await;
    }
    let local_only = matches!(
        command,
        Commands::Serve(_)
            | Commands::Service { .. }
            | Commands::Keys { .. }
            | Commands::Clients
            | Commands::Connect { .. }
            | Commands::Disconnect { .. }
            | Commands::ImportExecutor { .. }
    );
    let client_setup = matches!(
        command,
        Commands::Clients | Commands::Connect { .. } | Commands::Disconnect { .. }
    );
    if client_setup && cli.remote.is_some() {
        config.remote = remotes::resolve(&config, cli.remote.as_deref())?;
    }
    if cli.remote.is_some() && local_only && !client_setup {
        return Err("This command is local only".into());
    }
    if !local_only && !cli.standalone && cli.server.is_none() {
        config.remote = remotes::resolve(&config, cli.remote.as_deref())?;
        if let Some(r) = &config.remote {
            if !matches!(
                command,
                Commands::Search { .. }
                    | Commands::Describe { .. }
                    | Commands::Call { .. }
                    | Commands::Execute { .. }
                    | Commands::Resume { .. }
                    | Commands::Mcp { .. }
                    | Commands::Skills { .. }
                    | Commands::Auth { .. }
                    | Commands::Status
                    | Commands::Tui
                    | Commands::Whoami
                    | Commands::BrowserLogin
                    | Commands::Audit(_)
                    | Commands::Limits(_)
                    | Commands::Packages(_)
                    | Commands::Workspace(_)
            ) {
                return Err("Paired device cannot use this operator command. Choose --remote local explicitly.".into());
            }
            if let Commands::Mcp {
                profile: Some(p), ..
            } = &command
                && p != &r.profile
            {
                return Err("Profile does not match the paired device".into());
            }
            cli.server = Some(r.url.clone());
            if !matches!(command, Commands::Mcp { .. }) {
                eprintln!("Link target {} ({}, profile {})", r.name, r.url, r.profile)
            }
            if matches!(command, Commands::Whoami | Commands::Status) {
                print_json(&skills::response(r.client.get(format!("{}/v1/me", r.url))).await?);
                return Ok(());
            }
        }
    }
    if let Commands::Packages(p) = command {
        print_json(&crate::packages::run(&config, p).await?);
        return Ok(());
    }
    if let Commands::Skills {
        action: Some(SkillAction::ImportGit(p)),
        ..
    } = command
    {
        print_json(&crate::packages::import_git(&config, p).await?);
        return Ok(());
    }
    if let Commands::Skills {
        action: Some(SkillAction::Watch(options)),
        ..
    } = command
    {
        let remote = config
            .remote
            .as_ref()
            .ok_or("Select a paired gateway with --remote NAME")?;
        return sync::watch::run(remote.clone(), options).await;
    }
    if let Commands::Skills {
        action: Some(SkillAction::Sync(options)),
        app,
        name,
        file,
    } = command
    {
        if app.is_some() || name.is_some() || file.is_some() {
            return Err("Choose --skill or --source after sync".into());
        }
        let remote = config
            .remote
            .as_ref()
            .ok_or("Select a paired gateway with --remote NAME")?;
        print_json(&sync::run(remote, options).await?);
        return Ok(());
    }
    if let Commands::Connect {
        clients,
        all,
        setup,
        ..
    } = &mut command
    {
        clients::guide(&config, clients, *all, setup)?;
    }
    match &command {
        Commands::Keys { action, keep_file } => {
            print_json(&crate::keys::manage(&config, action, *keep_file)?);
            return Ok(());
        }
        Commands::Clients => {
            print_json(
                &clients::run(
                    &config,
                    clients::Plan {
                        action: "clients",
                        chosen: &[],
                        all: false,
                        dry: true,
                        profile: None,
                        transport: "stdio",
                        setup: &clients::Setup::default(),
                    },
                )
                .await?,
            );
            return Ok(());
        }
        Commands::Connect {
            clients,
            all,
            dry_run,
            profile,
            transport,
            setup,
        } => {
            print_json(
                &clients::run(
                    &config,
                    clients::Plan {
                        action: "connect",
                        chosen: clients,
                        all: *all,
                        dry: *dry_run,
                        profile: profile.clone(),
                        transport,
                        setup,
                    },
                )
                .await?,
            );
            return Ok(());
        }
        Commands::Disconnect {
            clients,
            all,
            dry_run,
        } => {
            print_json(
                &clients::run(
                    &config,
                    clients::Plan {
                        action: "disconnect",
                        chosen: clients,
                        all: *all,
                        dry: *dry_run,
                        profile: None,
                        transport: "stdio",
                        setup: &clients::Setup::default(),
                    },
                )
                .await?,
            );
            return Ok(());
        }
        _ => {}
    }
    #[cfg(unix)]
    if let Commands::TerminalJob { socket } = command {
        return crate::gateway::terminal::run(socket)
            .await
            .map_err(|_| "The sign-in session is unavailable".into());
    }
    let managed_client = if !cli.standalone
        && cli.server.is_none()
        && !matches!(command, Commands::Service { .. } | Commands::Serve(_))
        && daemon::managed(&config)
    {
        let (url, client) = crate::gateway::access::local_client(&config).await?;
        cli.server = Some(url);
        Some(client)
    } else {
        None
    };
    if let Commands::Profiles {
        action,
        slug,
        allow,
        allow_skills,
        read_only,
        tool_mode,
        max_result_bytes,
    } = &command
    {
        let payload = json!({"action":action,"slug":slug,"allow":allow,"allowSkills":allow_skills,"readOnly":read_only,"toolMode":tool_mode,"maxResultBytes":max_result_bytes});
        let result = if let Some(url) = cli.server.clone().or_else(|| {
            (!cli.standalone)
                .then(|| daemon::read_service_url(&config))
                .flatten()
        }) {
            let client = match managed_client {
                Some(client) => client,
                None => crate::gateway::access::client(&config, &url).await?,
            };
            gateway::post(&client, &url, "profiles", payload).await?
        } else {
            LinkEngine::open(config)?.profile_control(&payload)?
        };
        print_json(&result);
        return Ok(());
    }
    if let Commands::ImportExecutor {
        from,
        helpers,
        dry_run,
    } = &command
    {
        if cli.server.is_some() || daemon::probe_running_daemon(&config).await.is_some() {
            return Err("Use an offline local profile for migration".into());
        }
        let engine = LinkEngine::open(config)?;
        let result = crate::gateway::migrate::import(&engine, from, helpers.as_deref(), *dry_run)?;
        print_json(&result);
        return Ok(());
    }
    if matches!(
        command,
        Commands::Auth { .. }
            | Commands::Connections
            | Commands::Connection { .. }
            | Commands::Whoami
            | Commands::Access { .. }
            | Commands::Refresh { .. }
    ) {
        let url = cli
            .server
            .clone()
            .or_else(|| daemon::read_service_url(&config))
            .ok_or("Start Link first with mlink service start")?;
        let url = url.trim_end_matches('/');
        let http = match managed_client {
            Some(client) => client,
            None => crate::gateway::access::client(&config, url).await?,
        };
        if let Commands::Auth { action } = command {
            return gateway::auth(&config, url, action, http).await;
        }
        let data = if let Commands::Connection {
            action,
            slug,
            file,
            url: endpoint,
            dry_run,
            register,
            authorize,
            registration_file,
            confirm,
        } = command
        {
            if action == "review" && (endpoint.is_some() || file.is_some()) {
                return Err("Review the saved manifest without --url or --file".into());
            }
            let cfg = if matches!(action.as_str(), "remove" | "review")
                || endpoint.is_some() && registration_file.is_none()
            {
                Value::Null
            } else {
                let path = file
                    .or(registration_file)
                    .ok_or("Pass --url or --file with a private JSON connection file")?;
                let meta =
                    std::fs::symlink_metadata(&path).map_err(|_| "Cannot open connection file")?;
                if !meta.is_file() {
                    return Err("Expected a regular file".into());
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
                        return Err("Connection file must be owned by you with mode 0600".into());
                    }
                }
                serde_json::from_slice(
                    &std::fs::read(path).map_err(|_| "Cannot read connection file")?,
                )
                .map_err(|_| "Invalid connection JSON")?
            };
            gateway::post(
                &http,
                url,
                "manage",
                if let Some(endpoint)=endpoint{json!({"action":action,"slug":slug,"url":endpoint,"preview":dry_run,"register":register,"authorize":authorize,"registration":cfg})}else{json!({"action":action,"slug":slug,"config":cfg,"confirm":confirm})},
            )
            .await?
        } else if let Commands::Refresh { connection } = command {
            gateway::post(&http, url, "refresh", json!({"address":connection})).await?
        } else if let Commands::Access { target, action } = command {
            if let Some(action) = action {
                gateway::post(
                    &http,
                    url,
                    "access",
                    json!({"target":target,"action":action}),
                )
                .await?
            } else {
                let catalog = gateway::get(&http, format!("{url}/api/gateway/catalog")).await?;
                catalog["servers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|s| {
                        std::iter::once(s).chain(s["tools"].as_array().into_iter().flatten())
                    })
                    .find(|s| s["address"] == target)
                    .cloned()
                    .ok_or("Use an exact path or connection address")?
            }
        } else if matches!(command, Commands::Whoami) {
            let mut access = gateway::get(&http, format!("{url}/mcp/whoami")).await?;
            access["mcp"] = json!(format!("{url}/mcp"));
            access["host"] = json!(url);
            access
        } else {
            let response = gateway::get(&http, format!("{url}/api/gateway/catalog")).await?;
            let mut rows = response["servers"].as_array().cloned().unwrap_or_default();
            for row in &mut rows {
                row["tools"] = row["toolCount"].clone();
                row["lastRefreshedAt"] = row["auth"]["lastRefreshedAt"].clone();
            }
            json!({"version":env!("CARGO_PKG_VERSION"),"connections":rows,"status":"completed","execution":{"ok":true,"value":rows}})
        };
        print_json(&data);
        return Ok(());
    }
    // Handle commands that manage the server/daemon/TUI directly
    match command {
        Commands::Serve(options) => {
            options.apply(&mut config);
            let _owner = daemon::profile_lock(&config)?;
            crate::gateway::access::protect(&config)?;
            let engine = LinkEngine::open(config.clone())?;
            eprintln!(
                "mlink v{} listening on http://{}:{} (MCP: http://{}:{}/mcp, approvals: {:?})",
                env!("CARGO_PKG_VERSION"),
                config.host,
                config.port,
                config.host,
                config.port,
                config.approval_mode
            );
            http::serve(engine).await
        }
        Commands::Service { action } => {
            #[cfg(target_os = "macos")]
            if daemon::managed(&config) {
                print_json(&launchd::manage(&config, &action).await?);
                return Ok(());
            }
            let out = match action {
                #[cfg(target_os = "macos")]
                ServiceAction::Install { port } => launchd::install(&config, port).await?,
                #[cfg(target_os = "macos")]
                ServiceAction::Uninstall => {
                    return Err("No Link user service is installed for this profile".into());
                }
                ServiceAction::Start(options) => {
                    options.apply(&mut config);
                    daemon::start_daemon(&config).await?
                }
                ServiceAction::Stop => daemon::stop_daemon(&config).await?,
                ServiceAction::Restart {
                    bind,
                    port,
                    approvals,
                } => {
                    let previous = daemon::read_service_record(&config);
                    config.host = bind
                        .or_else(|| previous.as_ref().map(|p| p.host.clone()))
                        .unwrap_or(config.host);
                    config.port = port
                        .or_else(|| previous.as_ref().map(|p| p.port))
                        .unwrap_or(config.port);
                    config.approval_mode = approvals.unwrap_or(config.approval_mode);
                    daemon::stop_daemon(&config).await?;
                    daemon::start_daemon(&config).await?
                }
                ServiceAction::Status => daemon::daemon_status(&config).await,
            };
            print_json(&out);
            Ok(())
        }
        Commands::Mcp {
            with_local,
            transfer_grant,
            sync_skills,
            sync_on_request,
            tool_mode,
            profile,
            elicitation_mode,
        } => {
            if let Some(dir) = sync_skills {
                if config.remote.is_none() {
                    return Err("Automatic sync requires a paired --remote".into());
                }
                config.skill_sync = Some((dir, sync_on_request));
            }
            config.native_prompts = elicitation_mode == "native";
            if profile
                .as_deref()
                .is_some_and(|s| !crate::ids::validate_slug(s))
            {
                return Err("Invalid profile".into());
            }
            config.mcp_profile = config
                .remote
                .as_ref()
                .map(|r| r.profile.clone())
                .or_else(|| profile.clone().filter(|p| p != "default"));
            if tool_mode.is_some() {
                config.tool_mode = tool_mode;
            }
            if let Some(local) = with_local {
                if config.remote.is_none() || cli.remote.is_none() {
                    return Err("Explicitly select a named --remote for composition".into());
                }
                if config.native_prompts || config.skill_sync.is_some() {
                    return Err("Use browser reviews and a separate scoped skills watcher with the combined bridge".into());
                }
                return crate::mcp::combine::run(&config, local, transfer_grant).await;
            }
            if let Some(ref srv) = cli.server {
                if let Some(http) = managed_client {
                    return stdio::run_proxy_with_client(srv, &config, http).await;
                }
                return stdio::run_stdio_proxy(srv, &config).await;
            }
            if !cli.standalone
                && let Some(url) = daemon::read_service_url(&config)
                && daemon::probe_running_daemon(&config).await.is_some()
            {
                return stdio::run_stdio_proxy(&url, &config).await;
            }
            let engine = LinkEngine::open(config)?;
            let engine = if let Some(slug) = engine.config.mcp_profile.as_ref() {
                engine.scoped(engine.profile(slug, None)?)
            } else {
                engine
            };
            stdio::run_stdio_server(engine).await
        }
        Commands::Tui => {
            if let Some(url) = cli.server {
                if let Some(client) = managed_client {
                    return tui::run_managed(config, url, client).await;
                }
                return tui::run_client(&config, url).await;
            }
            if !cli.standalone
                && let Some(url) = daemon::read_service_url(&config)
            {
                if daemon::probe_running_daemon(&config).await.is_none() {
                    return Err("Registered gateway unavailable. Try mlink service status.".into());
                }
                return tui::run_client(&config, url).await;
            }
            let engine = LinkEngine::open(config)?;
            tui::run_tui(engine).await
        }
        other => {
            // If `--server` is explicitly passed (or a background daemon is running and not `--standalone`),
            // route over HTTP so stateful operations like pending approvals work against the live daemon!
            let remote_url = if let Some(srv) = cli.server {
                Some(srv)
            } else if !cli.standalone {
                if daemon::probe_running_daemon(&config).await.is_some() {
                    Some(daemon::read_service_url(&config).unwrap_or_else(|| config.base_url()))
                } else {
                    None
                }
            } else {
                None
            };

            let out = if let Some(url) = remote_url {
                dispatch_remote(&config, &url, other, managed_client).await?
            } else {
                let engine = LinkEngine::open(config)?;
                dispatch_local(&engine, other).await?
            };
            print_json(&out);
            Ok(())
        }
    }
}

async fn dispatch_local(engine: &LinkEngine, cmd: Commands) -> Result<Value, String> {
    match cmd {
        Commands::Search {
            query,
            namespace,
            limit,
            offset,
        } => {
            let mut args = json!({});
            if let Some(q) = query {
                args["query"] = Value::String(q);
            }
            if let Some(ns) = namespace {
                args["namespace"] = Value::String(ns);
            }
            if let Some(l) = limit {
                args["limit"] = Value::from(l);
            }
            if let Some(o) = offset {
                args["offset"] = Value::from(o);
            }
            engine.mcp_search(args).await
        }
        Commands::Describe { paths } => engine.mcp_describe(paths).await,
        Commands::Call {
            path,
            input,
            input_file,
        } => {
            let payload = read_json_input(input.as_deref(), input_file.as_deref())?;
            let calls = if let Some(p) = path {
                json!({ "path": p, "input": payload })
            } else {
                payload
            };
            engine.mcp_call(json!({ "calls": calls })).await
        }
        Commands::Execute { code, file } => {
            let program = read_text_source(code.as_deref(), file.as_deref())?;
            engine.mcp_execute(program).await
        }
        Commands::Resume {
            request_id,
            action,
            content,
            content_file,
        } => {
            let content_val = if content.is_some() || content_file.is_some() {
                Some(read_json_input(
                    content.as_deref(),
                    content_file.as_deref(),
                )?)
            } else {
                None
            };
            engine
                .mcp_resume(
                    &request_id,
                    ResumeResponse {
                        action,
                        content: content_val,
                    },
                )
                .await
        }
        Commands::Binding { file } => {
            engine
                .binding_control(read_json_input(None, Some(&file))?)
                .await
        }
        Commands::Proposal { file } => engine.propose(read_json_input(None, Some(&file))?).await,
        Commands::Directory { file } => {
            engine.directory_control(read_json_input(None, Some(&file))?)
        }
        Commands::Events { .. } => Err("Use events on the running private gateway".into()),
        Commands::Workflow { .. } => Err("Run the gateway before submitting a workflow".into()),
        Commands::Workspace(cmd) => engine.workspace_control(None, cmd),
        Commands::Policy(cmd) => engine.policy_control(cmd).await,
        Commands::BrowserLogin => Err("Browser login requires the running gateway".into()),
        Commands::Audit(cmd) => engine.audit_export(cmd),
        Commands::Limits(cmd) => engine.limit_control(cmd),
        Commands::Skills {
            action: Some(action),
            ..
        } => engine.registry(action.request()?),
        Commands::Skills {
            action: None,
            app,
            name,
            file,
        } => {
            let mut args = json!({});
            if let Some(a) = app {
                args["app"] = Value::String(a);
            }
            if let Some(n) = name {
                args["name"] = Value::String(n);
            }
            if let Some(f) = file {
                args["file"] = Value::String(f);
            }
            engine.mcp_skills(args).await
        }
        Commands::Apps { action } => match action {
            AppsAction::List => Ok(json!({
                "apps": engine.db.list_apps().map_err(|e| e.to_string())?
            })),
            AppsAction::Get { app } => {
                let rec = engine
                    .db
                    .get_app(&app)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("App '{app}' not found"))?;
                let links = engine.db.list_account_links(&rec.id).unwrap_or_default();
                let manifest = engine.load_app_manifest(&rec).await.ok();
                Ok(json!({
                    "app": rec,
                    "links": links,
                    "tools": manifest.as_ref().map(|m| &m.tools),
                    "providers": manifest.as_ref().map(|m| &m.providers),
                }))
            }
            AppsAction::Create {
                name,
                slug,
                files,
                no_deploy,
            } => {
                let src = load_source_files(&files)?;
                engine
                    .create_app(&name, slug.as_deref(), src, !no_deploy)
                    .await
            }
            AppsAction::Source { app, out } => {
                let rec = engine
                    .db
                    .get_app(&app)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("App '{app}' not found"))?;
                let files = engine
                    .db
                    .get_head_source_files(&rec)
                    .map_err(|e| e.to_string())?;
                if let Some(out_dir) = out {
                    write_source_dir(&out_dir, &files)?;
                    Ok(json!({
                        "app": rec.id,
                        "commit": rec.head_commit,
                        "writtenTo": out_dir,
                        "filesCount": files.len(),
                    }))
                } else {
                    Ok(json!({
                        "app": rec.id,
                        "commit": rec.head_commit,
                        "files": files,
                    }))
                }
            }
            AppsAction::Commit {
                app,
                files,
                message,
                expected,
            } => {
                let src = load_source_files(&files)?;
                engine
                    .commit_app(&app, src, &message, expected.as_deref())
                    .await
            }
            AppsAction::Deploy {
                app,
                commit,
                files,
                message,
            } => {
                let src = files.as_deref().map(load_source_files).transpose()?;
                engine
                    .deploy_app(&app, commit.as_deref(), src, Some(&message))
                    .await
            }
            AppsAction::Rollback { app, deployment } => {
                engine.rollback_app(&app, &deployment).await
            }
            AppsAction::History { app } => {
                let rec = engine
                    .db
                    .get_app(&app)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("App '{app}' not found"))?;
                let commits = engine.db.list_commits(&rec.id, 30).unwrap_or_default();
                let deployments = engine.db.list_deployments(&rec.id).unwrap_or_default();
                Ok(json!({
                    "app": rec.id,
                    "activeDeployment": rec.active_deployment,
                    "commits": commits,
                    "deployments": deployments,
                }))
            }
            AppsAction::Copy { app, name } => engine.copy_app(&app, &name).await,
            AppsAction::Delete { app } => engine.delete_app(&app).await,
            AppsAction::ImportMcp {
                name,
                slug,
                url,
                command,
                args,
                allow_read,
                allow_write,
                no_network,
                unscoped,
                headers,
            } => {
                let scope = if unscoped
                    || (allow_read.is_empty() && allow_write.is_empty() && !no_network)
                {
                    Value::Null
                } else {
                    json!({"allowedReadPaths":allow_read,"allowedWritePaths":allow_write,"allowNetwork":!no_network})
                };
                let hdrs = parse_headers(&headers)?;
                let cfg = if let Some(u) = url {
                    McpConnectorConfig::Http {
                        url: u,
                        headers: hdrs,
                        auth_account_requirement: None,
                    }
                } else if let Some(c) = command {
                    McpConnectorConfig::Stdio {
                        command: c,
                        args,
                        process_scope: scope,
                        env: HashMap::new(),
                    }
                } else {
                    return Err("Specify either --url or --command".to_string());
                };
                engine.import_mcp_app(&name, slug.as_deref(), cfg).await
            }
            AppsAction::ImportOpenapi {
                name,
                slug,
                spec_file,
                spec_url,
                base_url,
                auth_header,
                auth_prefix,
                headers,
            } => {
                let hdrs = parse_headers(&headers)?;
                let raw = if let Some(path) = spec_file {
                    std::fs::read_to_string(&path)
                        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?
                } else if let Some(u) = spec_url {
                    crate::connectors::openapi::fetch_spec(engine, &u, &hdrs, base_url.as_deref())
                        .await?
                } else {
                    return Err("Provide either --spec-file or --spec-url".to_string());
                };
                engine
                    .import_openapi_with_auth(
                        &name,
                        slug.as_deref(),
                        &raw,
                        base_url.as_deref(),
                        hdrs,
                        crate::connectors::openapi::OpenApiAuth {
                            auth_header,
                            auth_prefix,
                        },
                    )
                    .await
            }
            AppsAction::ImportGraphql {
                name,
                slug,
                endpoint,
                headers,
            } => {
                let hdrs = parse_headers(&headers)?;
                engine
                    .import_graphql_app(&name, slug.as_deref(), &endpoint, hdrs)
                    .await
            }
        },
        Commands::Accounts { action } => match action {
            AccountsAction::List { provider } => Ok(json!({
                "accounts": engine.list_accounts_redacted(provider.as_deref())?
            })),
            AccountsAction::Add {
                provider,
                method,
                label,
                fields,
                fields_file,
                hosts,
            } => {
                let fields_val = read_json_input(fields.as_deref(), fields_file.as_deref())?;
                let hosts_opt = if hosts.is_empty() { None } else { Some(hosts) };
                engine
                    .add_account(&provider, &method, &label, fields_val, hosts_opt)
                    .await
            }
            AccountsAction::Link {
                app,
                scope,
                requirement,
                account,
            } => {
                engine
                    .link_account_to_app(&app, &scope, &requirement, &account)
                    .await
            }
            AccountsAction::Unlink {
                app,
                scope,
                requirement,
                account,
            } => {
                engine
                    .unlink_account_from_app(&app, &scope, &requirement, &account)
                    .await
            }
            AccountsAction::Delete { account } => engine.delete_account(&account).await,
        },
        Commands::Approvals { action } => match action {
            ApprovalsAction::Grants { action } => engine.grant_list(match action.as_str() {
                "clear" => "session",
                "clear-all" => "all",
                _ => "",
            }),
            ApprovalsAction::List => Ok(json!({ "pending": engine.list_pending_approvals() })),
            ApprovalsAction::Decide {
                request_id,
                scope,
                action,
                content,
            } => {
                let content_val = content
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()
                    .map_err(|e| format!("Invalid --content JSON: {e}"))?;
                engine
                    .user_decide(
                        &request_id,
                        ResumeResponse {
                            action,
                            content: content_val,
                        },
                        &scope,
                    )
                    .await
            }
        },
        Commands::Activity { limit } => Ok(json!({
            "calls": engine.db.list_tool_calls(limit).map_err(|e| e.to_string())?
        })),
        Commands::Schedules { app } => Ok(json!({
            "schedules": engine.db.list_schedules(app.as_deref()).map_err(|e| e.to_string())?
        })),
        Commands::Status => Ok(engine.status_snapshot().await),
        _ => unreachable!(),
    }
}

/// PathSegmentsMut encodes embedded slashes, percent signs and delimiters.
/// Reject whole dot segments because URL parsers otherwise normalize them away.
pub(crate) fn remote_path(base: &str, segments: &[&str]) -> Result<url::Url, String> {
    let mut url = url::Url::parse(base).map_err(|_| "Invalid server URL")?;
    if segments
        .iter()
        .any(|s| matches!(*s, "" | "." | "..") || s.chars().any(char::is_control))
    {
        return Err("Invalid remote identifier".into());
    }
    url.path_segments_mut()
        .map_err(|_| "Invalid server URL")?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

async fn dispatch_remote(
    config: &Config,
    base_url: &str,
    cmd: Commands,
    managed_client: Option<reqwest::Client>,
) -> Result<Value, String> {
    let base = base_url.trim_end_matches('/');
    let http = match managed_client {
        Some(client) => client,
        None => crate::gateway::access::client(config, base).await?,
    };

    let api = if config.remote.is_some() {
        format!("{base}/client")
    } else {
        base.to_string()
    };
    let resp = match cmd {
        Commands::BrowserLogin=>http.post(format!("{base}/v1/browser-login")).json(&json!({})).send().await,
        Commands::Limits(cmd)=>http.post(format!("{base}/v1/limits")).json(&cmd).send().await,
        Commands::Audit(cmd)=>http.get(format!("{base}/v1/audit")).query(&cmd).send().await,
        Commands::Policy(cmd)=>http.post(format!("{base}/v1/policy")).json(&cmd).send().await,
        Commands::Binding{file}=>http.post(format!("{base}/v1/bindings")).json(&read_json_input(None,Some(&file))?).send().await,
        Commands::Proposal{file}=>http.post(format!("{base}/v1/proposals")).json(&read_json_input(None,Some(&file))?).send().await,
        Commands::Directory{file}=>http.post(format!("{base}/v1/directory")).json(&read_json_input(None,Some(&file))?).send().await,
        Commands::Events{file}=>http.post(format!("{base}/v1/events")).json(&read_json_input(None,Some(&file))?).send().await,
        Commands::Workflow{file}=>http.post(format!("{base}/v1/workflows")).json(&read_json_input(None,Some(&file))?).send().await,
        Commands::Workspace(cmd)=>http.post(format!("{base}/v1/workspace")).json(&cmd).send().await,
        Commands::Status => http.get(format!("{base}/v1/status")).send().await,
        Commands::Activity { limit } => {
            http.get(format!("{base}/v1/activity?limit={limit}"))
                .send()
                .await
        }
        Commands::Schedules { app } => {
            http.get(format!("{base}/v1/schedules")).query(&[("app", app)]).send().await
        }
        Commands::Skills { action:Some(action),.. } =>return skills::remote(&http,base,action,config.remote.is_some()).await,
        Commands::Skills { action:None, app, name, file } => {
            let mut body = json!({});
            if let Some(a) = app {
                body["app"] = Value::String(a);
            }
            if let Some(n) = name {
                body["name"] = Value::String(n);
            }
            if let Some(f) = file {
                body["file"] = Value::String(f);
            }
            let endpoint=if config.remote.is_some(){format!("{api}/v1/tools/skills")}else{format!("{base}/v1/skills")};
            http.post(endpoint).json(&body).send().await
        }
        Commands::Search {
            query,
            namespace,
            limit,
            offset,
        } => {
            let mut body = json!({});
            if let Some(q) = query {
                body["query"] = Value::String(q);
            }
            if let Some(ns) = namespace {
                body["namespace"] = Value::String(ns);
            }
            if let Some(l) = limit {
                body["limit"] = Value::from(l);
            }
            if let Some(o) = offset {
                body["offset"] = Value::from(o);
            }
            http.post(format!("{api}/v1/tools/search"))
                .json(&body)
                .send()
                .await
        }
        Commands::Describe { paths } => {
            http.post(format!("{api}/v1/tools/describe"))
                .json(&json!({ "paths": paths }))
                .send()
                .await
        }
        Commands::Call {
            path,
            input,
            input_file,
        } => {
            let payload = read_json_input(input.as_deref(), input_file.as_deref())?;
            let calls = if let Some(p) = path {
                json!({ "path": p, "input": payload })
            } else {
                payload
            };
            http.post(format!("{api}/v1/tools/call"))
                .json(&json!({ "calls": calls }))
                .send()
                .await
        }
        Commands::Execute { code, file } => {
            let program = read_text_source(code.as_deref(), file.as_deref())?;
            http.post(format!("{api}/v1/tools/execute"))
                .json(&json!({ "code": program }))
                .send()
                .await
        }
        Commands::Resume {
            request_id,
            action,
            content,
            content_file,
        } => {
            let content_val = if content.is_some() || content_file.is_some() {
                Some(read_json_input(
                    content.as_deref(),
                    content_file.as_deref(),
                )?)
            } else {
                None
            };
            http.post(format!("{api}/v1/tools/resume"))
                .json(&json!({
                    "requestId": request_id,
                    "response": { "action": action, "content": content_val }
                }))
                .send()
                .await
        }
        Commands::Approvals { action } => match action {
            ApprovalsAction::Grants{action}=>http.post(format!("{base}/v1/approvals/grants")).json(&json!({"clear":match action.as_str(){"clear"=>"session","clear-all"=>"all",_=>""}})).send().await,
            ApprovalsAction::List => http.get(format!("{base}/v1/approvals")).send().await,
            ApprovalsAction::Decide {
                request_id,scope,
                action,
                content,
            } => {
                let content_val: Option<Value> = content
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()
                    .map_err(|e| format!("Invalid --content JSON: {e}"))?;
                http.post(remote_path(base, &["v1", "approvals", &request_id])?)
                    .json(&json!({ "action": action, "content": content_val,"scope":scope }))
                    .send()
                    .await
            }
        },
        Commands::Apps { action } => match action {
            AppsAction::List => http.get(format!("{base}/v1/apps")).send().await,
            AppsAction::Get { app } => http.get(remote_path(base, &["v1", "apps", &app])?).send().await,
            AppsAction::Create {
                name,
                slug,
                files,
                no_deploy,
            } => {
                let src = load_source_files(&files)?;
                http.post(format!("{base}/v1/apps"))
                    .json(&json!({ "name": name, "slug": slug, "files": src, "deploy": !no_deploy }))
                    .send()
                    .await
            }
            AppsAction::Source { app, out } => {
                let r = http
                    .get(remote_path(base, &["v1", "apps", &app, "source"])?)
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                if !r.status().is_success() {
                    return Err(format!("Source download failed with HTTP {}", r.status().as_u16()));
                }
                let val: Value = r.json().await.map_err(|e| e.to_string())?;
                if let Some(out_dir) = out {
                    let files: Vec<SourceFile> =
                        serde_json::from_value(val["files"].clone()).map_err(|_| "Invalid remote source file list")?;
                    write_source_dir(&out_dir, &files)?;
                    return Ok(json!({ "writtenTo": out_dir, "filesCount": files.len() }));
                }
                return Ok(val);
            }
            AppsAction::Commit {
                app,
                files,
                message,
                expected,
            } => {
                let src = load_source_files(&files)?;
                http.post(remote_path(base, &["v1", "apps", &app, "commits"])?)
                    .json(&json!({ "files": src, "message": message, "expected": expected }))
                    .send()
                    .await
            }
            AppsAction::Deploy {
                app,
                commit,
                files,
                message,
            } => {
                let src = files.as_deref().map(load_source_files).transpose()?;
                http.post(remote_path(base, &["v1", "apps", &app, "deploy"])?)
                    .json(&json!({ "commit": commit, "files": src, "message": message }))
                    .send()
                    .await
            }
            AppsAction::Rollback { app, deployment } => {
                http.post(remote_path(base, &["v1", "apps", &app, "rollback"])?)
                    .json(&json!({ "deployment": deployment }))
                    .send()
                    .await
            }
            AppsAction::History { app } => {
                http.get(remote_path(base, &["v1", "apps", &app, "history"])?)
                    .send()
                    .await
            }
            AppsAction::Copy { app, name } => {
                http.post(remote_path(base, &["v1", "apps", &app, "copy"])?)
                    .json(&json!({ "name": name }))
                    .send()
                    .await
            }
            AppsAction::Delete { app } => {
                http.delete(remote_path(base, &["v1", "apps", &app])?).send().await
            }
            AppsAction::ImportMcp {
                name,
                slug,
                url,
                command,
                args,allow_read,allow_write,no_network,unscoped,
                headers,
            } => {
                let scope=if unscoped || (allow_read.is_empty()&&allow_write.is_empty()&&!no_network){Value::Null}else{json!({"allowedReadPaths":allow_read,"allowedWritePaths":allow_write,"allowNetwork":!no_network})};
                let hdrs = parse_headers(&headers)?;
                http.post(format!("{base}/v1/apps/import/mcp"))
                    .json(&json!({
                        "name": name, "slug": slug, "url": url, "command": command, "args": args, "headers": hdrs,"processScope":scope
                    }))
                    .send()
                    .await
            }
            AppsAction::ImportOpenapi {
                name,
                slug,
                spec_file,
                spec_url,
                base_url,
                auth_header,
                auth_prefix,
                headers,
            } => {
                let hdrs = parse_headers(&headers)?;
                let spec = spec_file
                    .as_deref()
                    .map(|p| std::fs::read_to_string(p).map_err(|e| e.to_string()))
                    .transpose()?;
                http.post(format!("{base}/v1/apps/import/openapi"))
                    .json(&json!({
                        "name": name, "slug": slug, "spec": spec, "specUrl": spec_url, "baseUrl": base_url, "headers": hdrs, "authHeader":auth_header, "authPrefix":auth_prefix
                    }))
                    .send()
                    .await
            }
            AppsAction::ImportGraphql {
                name,
                slug,
                endpoint,
                headers,
            } => {
                let hdrs = parse_headers(&headers)?;
                http.post(format!("{base}/v1/apps/import/graphql"))
                    .json(&json!({
                        "name": name, "slug": slug, "endpoint": endpoint, "headers": hdrs
                    }))
                    .send()
                    .await
            }
        },
        Commands::Accounts { action } => match action {
            AccountsAction::List { provider } => {
                http.get(format!("{base}/v1/accounts")).query(&[("provider", provider)]).send().await
            }
            AccountsAction::Add {
                provider,
                method,
                label,
                fields,
                fields_file,
                hosts,
            } => {
                let fields_val =
                    read_json_input(fields.as_deref(), fields_file.as_deref())?;
                let hosts_opt = if hosts.is_empty() { None } else { Some(hosts) };
                http.post(format!("{base}/v1/accounts"))
                    .json(&json!({
                        "provider": provider, "method": method, "label": label, "fields": fields_val, "hosts": hosts_opt
                    }))
                    .send()
                    .await
            }
            AccountsAction::Link {
                app,
                scope,
                requirement,
                account,
            } => {
                http.post(format!("{base}/v1/accounts/link"))
                    .json(&json!({ "app": app, "scope": scope, "requirement": requirement, "account": account }))
                    .send()
                    .await
            }
            AccountsAction::Unlink {
                app,
                scope,
                requirement,
                account,
            } => {
                http.post(format!("{base}/v1/accounts/unlink"))
                    .json(&json!({ "app": app, "scope": scope, "requirement": requirement, "account": account }))
                    .send()
                    .await
            }
            AccountsAction::Delete { account } => {
                http.delete(remote_path(base, &["v1", "accounts", &account])?)
                    .send()
                    .await
            }
        },
        _ => unreachable!(),
    }
    .map_err(|e| format!("Request to {base} failed: {e}"))?;

    let status = resp.status();
    let val: Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid JSON response from {base}: {e}"))?;
    if !status.is_success() {
        let msg = val["error"]["message"].as_str().unwrap_or("Request failed");
        return Err(format!("HTTP {}: {msg}", status.as_u16()));
    }
    Ok(val)
}

fn print_json(val: &Value) {
    if std::io::stdout().is_terminal() {
        println!(
            "{}",
            serde_json::to_string_pretty(val).unwrap_or_else(|_| val.to_string())
        );
    } else {
        println!("{}", val);
    }
}

fn read_json_input(inline: Option<&str>, file: Option<&str>) -> Result<Value, String> {
    if let Some(f) = file {
        let raw = if f == "-" {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| e.to_string())?;
            s
        } else {
            std::fs::read_to_string(f).map_err(|e| format!("Failed to read {f}: {e}"))?
        };
        return serde_json::from_str(&raw).map_err(|e| format!("Invalid JSON in {f}: {e}"));
    }
    if let Some(raw) = inline {
        return serde_json::from_str(raw).map_err(|e| format!("Invalid JSON input: {e}"));
    }
    Ok(json!({}))
}

fn read_text_source(inline: Option<&str>, file: Option<&str>) -> Result<String, String> {
    if let Some(f) = file {
        if f == "-" {
            let mut s = String::new();
            std::io::stdin()
                .read_to_string(&mut s)
                .map_err(|e| e.to_string())?;
            return Ok(s);
        }
        return std::fs::read_to_string(f).map_err(|e| format!("Failed to read {f}: {e}"));
    }
    inline
        .map(String::from)
        .ok_or_else(|| "Provide either --code or --file".to_string())
}

fn parse_headers(raw: &[String]) -> Result<HashMap<String, String>, String> {
    let mut map = HashMap::new();
    for item in raw {
        let (k, v) = item
            .split_once(':')
            .ok_or_else(|| format!("Invalid --header '{item}' (expected 'Key: Value')"))?;
        map.insert(k.trim().to_string(), v.trim().to_string());
    }
    Ok(map)
}

pub fn load_source_files(path: &Path) -> Result<Vec<SourceFile>, String> {
    if path.is_symlink() {
        return Err("Source path must not be a symlink".into());
    }
    if path.is_file() {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            let files: Vec<SourceFile> = serde_json::from_str(&raw)
                .map_err(|e| format!("Invalid source JSON array: {e}"))?;
            return Ok(files);
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("index.ts")
            .to_string();
        return Ok(vec![SourceFile {
            path: name,
            content: raw,
        }]);
    }
    if !path.is_dir() {
        return Err(format!("Source path '{}' does not exist", path.display()));
    }
    let mut out = Vec::new();
    collect_dir_recursive(path, path, &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn collect_dir_recursive(root: &Path, cur: &Path, out: &mut Vec<SourceFile>) -> Result<(), String> {
    for entry in std::fs::read_dir(cur).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        let fname = entry.file_name();
        let name_str = fname.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git" | ".link" | "node_modules" | ".DS_Store" | "target"
        ) {
            continue;
        }
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            collect_dir_recursive(root, &p, out)?;
        } else if kind.is_file() {
            let meta = std::fs::metadata(&p).map_err(|e| e.to_string())?;
            if meta.len() > 2_000_000 {
                return Err(format!(
                    "Source file '{}' ({} bytes) exceeds 2,000,000 byte limit",
                    p.display(),
                    meta.len()
                ));
            }
            let rel = p
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            let content = std::fs::read_to_string(&p)
                .map_err(|e| format!("Failed to read UTF-8 source file '{rel}': {e}"))?;
            out.push(SourceFile { path: rel, content });
        } else {
            return Err(format!(
                "Refusing symlink or special source file '{}'",
                p.display()
            ));
        }
    }
    Ok(())
}

fn write_source_dir(out_dir: &Path, files: &[SourceFile]) -> Result<(), String> {
    if out_dir.is_symlink() {
        return Err("Output directory must not be a symlink".into());
    }
    // Validate the entire export using portable names before writing any files.
    for file in files {
        if file.path.contains(['\\', '\0', ':'])
            || file
                .path
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
            || Path::new(&file.path)
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(format!("Unsafe source file path '{}'", file.path));
        }
    }
    if out_dir.exists() {
        let mut entries = std::fs::read_dir(out_dir).map_err(|e| e.to_string())?;
        if entries.next().is_some() {
            return Err(format!(
                "Output directory '{}' is not empty; choose an empty or new directory",
                out_dir.display()
            ));
        }
    }
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    for f in files {
        let dest = out_dir.join(&f.path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&dest, &f.content).map_err(|e| e.to_string())?;
    }
    Ok(())
}
