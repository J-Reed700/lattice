//! Headless Memory Hub server and client management CLI.
//!
//! Subcommands:
//! - `serve` (default): acquire `data_dir/.lattice.lock`, open `lattice.db` and
//!   run migrations, build a headless `Container`, mount the hub router, and
//!   serve stateless Streamable HTTP `/mcp` with graceful SIGINT/SIGTERM drain.
//! - `client create --name <name> --preset <owner|builder|spoke> [--data-dir <dir>] [--token-file <path>]`
//! - `client revoke --id <id> [--data-dir <dir>]`
//! - `client list [--data-dir <dir>]`
//! - `uplink --hub <url> --file <path> [--vault <id>] [--token-file <path>]`

use lattice::bootstrap::headless_hub::{
    is_default_data_dir, resolve_cas_library_root, APP_DATA_DIR_NAME,
};
use lattice::bootstrap::{acquire_instance_lock, load_or_create_instance_id, mount_headless_hub};
use lattice::features::hub::pull_sync::HubPullSyncService;
use lattice::features::hub::repository::{grant_store, proposal_store, spoke_store};
use lattice::features::hub::spoke_client::SpokeHttpClient;
use lattice::features::hub::uplink::{EnvOrFileTokenProvider, SpokeTokenProvider};
use lattice::features::hub::HubConfig;
use lattice::features::settings::repository::SettingsRepository;
use lattice::infrastructure::persistence::database::DatabaseConnection;
use lattice::infrastructure::setup::database::{open_existing_database_no_migrate, setup_database};
use lattice::infrastructure::storage::content_addressed_storage::ContentAddressedStorage;
use lattice_core::application::ports::{ContentAddressedStoragePort, SettingsRepositoryPort};
use lattice_hub::domain::{
    Grant, GrantableSensitivity, ImportFilename, ImportMeta, Sensitivity, VaultId, VaultSelector,
};
use lattice_mcp::OriginHostPolicy;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use url::Url;

const DEFAULT_BIND_ADDR: &str = "127.0.0.1:7420";

enum Command {
    Serve(ServeArgs),
    ClientCreate(ClientCreateArgs),
    ClientRevoke(ClientRevokeArgs),
    ClientList {
        data_dir: Option<PathBuf>,
    },
    ProposalsList {
        data_dir: Option<PathBuf>,
        state: Option<String>,
        limit: Option<u32>,
        cursor: Option<String>,
    },
    ProposalsDecide {
        data_dir: Option<PathBuf>,
        id: String,
        accept: bool,
    },
    UplinkSpace(UplinkSpaceArgs),
    Uplink(UplinkArgs),
    PullSync(PullSyncArgs),
    Help,
}

struct UplinkSpaceArgs {
    data_dir: Option<PathBuf>,
    space: String,
    remote_vault: Option<String>,
    enabled: bool,
}

struct PullSyncArgs {
    hub_url: String,
    data_dir: Option<PathBuf>,
    token_file: Option<PathBuf>,
    disconnect: bool,
    allow_insecure_http: bool,
}

struct UplinkArgs {
    hub_url: String,
    file: PathBuf,
    vault: Option<String>,
    token_file: Option<PathBuf>,
    allow_insecure_http: bool,
}

struct ServeArgs {
    data_dir: Option<PathBuf>,
    bind: String,
    allow_hosts: Vec<String>,
    allow_origins: Vec<String>,
    default_vault_sensitivity: Sensitivity,
}

enum ClientPreset {
    Owner,
    Builder,
    Spoke,
    SpokeSync,
}

impl ClientPreset {
    fn from_str_name(raw: &str) -> Result<Self, String> {
        match raw {
            "owner" => Ok(Self::Owner),
            "builder" => Ok(Self::Builder),
            "spoke" => Ok(Self::Spoke),
            "spoke-sync" => Ok(Self::SpokeSync),
            other => Err(format!(
                "unknown preset '{other}' (expected owner, builder, spoke, or spoke-sync)"
            )),
        }
    }

    fn into_grant(self) -> Grant {
        match self {
            Self::Owner => Grant::owner_default(),
            Self::Builder => Grant::builder_default(),
            Self::Spoke => Grant::spoke_write_only(VaultSelector::all()),
            Self::SpokeSync => Grant::spoke_sync(
                VaultSelector::all(),
                GrantableSensitivity::SENSITIVE,
                VaultSelector::all(),
            ),
        }
    }
}

struct ClientCreateArgs {
    data_dir: Option<PathBuf>,
    name: String,
    preset: ClientPreset,
    token_file: Option<PathBuf>,
}

struct ClientRevokeArgs {
    data_dir: Option<PathBuf>,
    id: String,
}

fn command_data_dir(command: &Command) -> Option<&Path> {
    match command {
        Command::Serve(args) => args.data_dir.as_deref(),
        Command::PullSync(args) => args.data_dir.as_deref(),
        Command::ClientCreate(args) => args.data_dir.as_deref(),
        Command::ClientRevoke(args) => args.data_dir.as_deref(),
        Command::ClientList { data_dir }
        | Command::ProposalsList { data_dir, .. }
        | Command::ProposalsDecide { data_dir, .. } => data_dir.as_deref(),
        Command::UplinkSpace(args) => args.data_dir.as_deref(),
        Command::Uplink(_) | Command::Help => None,
    }
}

/// Configures process storage roots before spawning the Tokio runtime so
/// `Container` (`CoreModule`, `IndexingModule` CAS) and CLI commands agree:
/// - Custom `--data-dir`: sets `LATTICE_HOME` to that directory so CAS blobs
///   live strictly under `<data_dir>/files` and never touch `~/.lattice/files/`.
/// - Default data dir: claims the user's home so `lattice-hub` shares
///   `~/.lattice/files/` (or an explicit `LATTICE_HOME`) with the desktop app.
fn configure_storage_roots(command: &Command) {
    if matches!(command, Command::Help | Command::Uplink(_)) {
        return;
    }
    match command_data_dir(command) {
        Some(custom_dir)
            if !custom_dir.as_os_str().is_empty() && !is_default_data_dir(custom_dir) =>
        {
            std::env::set_var(
                lattice_core::shared::fs::roots::LATTICE_HOME_ENV,
                custom_dir,
            );
        }
        _ => {
            lattice_core::shared::fs::roots::use_the_users_home();
        }
    }
}

fn main() {
    let command = match parse_args(std::env::args().skip(1)) {
        Ok(cmd) => cmd,
        Err(err) => {
            eprintln!("Error: {err}");
            std::process::exit(1);
        }
    };
    configure_storage_roots(&command);

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("Fatal: failed to build Tokio runtime: {err}");
            std::process::exit(1);
        }
    };

    if let Err(err) = runtime.block_on(async_main(command)) {
        eprintln!("Error: {err}");
        std::process::exit(1);
    }
}

async fn async_main(command: Command) -> Result<(), String> {
    match command {
        Command::Help => {
            print_usage();
            Ok(())
        }
        Command::Serve(args) => run_serve(args).await,
        Command::ClientCreate(args) => run_client_create(args).await,
        Command::ClientRevoke(args) => run_client_revoke(args).await,
        Command::ClientList { data_dir } => run_client_list(data_dir).await,
        Command::ProposalsList {
            data_dir,
            state,
            limit,
            cursor,
        } => run_proposals_list(data_dir, state, limit, cursor).await,
        Command::ProposalsDecide {
            data_dir,
            id,
            accept,
        } => run_proposals_decide(data_dir, id, accept).await,
        Command::UplinkSpace(args) => run_uplink_space(args).await,
        Command::Uplink(args) => run_uplink(args).await,
        Command::PullSync(args) => run_pull_sync(args).await,
    }
}

/// Opens an existing migrated `lattice.db` for admin CLI commands without ever
/// creating a new database, running migrations, or repairing a corrupt file.
///
/// This guarantees a typo in `--data-dir` fails cleanly instead of creating an
/// empty database, and allows live `client`/`proposals`/`uplink-space` commands
/// while `lattice-hub serve` or the desktop app is running.
async fn open_admin_database(data_dir: &Path) -> Result<DatabaseConnection, String> {
    let db_path = data_dir.join("lattice.db");
    if !db_path.is_file() {
        return Err(format!(
            "database not found at {}; start Lattice or run `lattice-hub serve --data-dir {}` first",
            db_path.display(),
            data_dir.display()
        ));
    }
    open_existing_database_no_migrate(db_path)
        .await
        .map_err(|err| err.to_string())
}

async fn run_uplink_space(args: UplinkSpaceArgs) -> Result<(), String> {
    let data_dir = resolve_data_dir(args.data_dir)?;
    let conn = open_admin_database(&data_dir).await?;
    spoke_store::set_uplink_space_mapping(
        conn.database(),
        &args.space,
        args.enabled,
        args.remote_vault.as_deref(),
    )
    .await
    .map_err(|err| err.to_string())?;
    println!(
        "uplink-space {} enabled={} remote_vault={}",
        args.space,
        args.enabled,
        args.remote_vault.as_deref().unwrap_or("(same)")
    );
    Ok(())
}

async fn run_pull_sync(args: PullSyncArgs) -> Result<(), String> {
    let hub_url = Url::parse(&args.hub_url)
        .map_err(|err| format!("invalid --hub URL '{}': {err}", args.hub_url))?;
    let data_dir = resolve_data_dir(args.data_dir)?;
    let _instance_lock = acquire_instance_lock(&data_dir).map_err(|err| err.to_string())?;
    let conn = setup_database(data_dir.join("lattice.db"))
        .await
        .map_err(|err| err.to_string())?;

    let token_ref = args.token_file.as_deref().and_then(Path::to_str);
    let token = EnvOrFileTokenProvider
        .resolve(token_ref)
        .await
        .map_err(|err| err.to_string())?;

    let cas_root = resolve_cas_library_root(&data_dir)?;
    let cas = Arc::new(ContentAddressedStorage::with_root(cas_root))
        as Arc<dyn ContentAddressedStoragePort>;
    let service = HubPullSyncService::new(conn.database().clone(), cas, &data_dir)
        .with_allow_insecure_http(args.allow_insecure_http);
    let state = service
        .run_pull_sync(hub_url, token, args.disconnect)
        .await
        .map_err(|err| err.to_string())?;

    println!(
        "pull-sync {}: docs_synced={} docs_deduped={} memories_synced={} memories_deduped={} disconnected={}",
        state.state,
        state.docs_synced,
        state.docs_deduped,
        state.memories_synced,
        state.memories_deduped,
        state.disconnect_on_complete
    );
    Ok(())
}

async fn run_uplink(args: UplinkArgs) -> Result<(), String> {
    let hub_url = Url::parse(&args.hub_url)
        .map_err(|err| format!("invalid --hub URL '{}': {err}", args.hub_url))?;
    let token_ref = args.token_file.as_deref().and_then(Path::to_str);
    let token = EnvOrFileTokenProvider
        .resolve(token_ref)
        .await
        .map_err(|err| err.to_string())?;
    let client = SpokeHttpClient::new_with_options(hub_url, token, args.allow_insecure_http)
        .map_err(|err| err.to_string())?;

    let filename_str = args
        .file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            format!(
                "file path {} has no valid UTF-8 filename",
                args.file.display()
            )
        })?;
    let filename = ImportFilename::new(filename_str).map_err(|err| err.to_string())?;
    let mut meta = ImportMeta::new(filename);
    if let Some(vault_raw) = args.vault {
        let vault = VaultId::new(vault_raw).map_err(|err| err.to_string())?;
        meta = meta.with_target_vault(vault);
    }

    let digest = SpokeHttpClient::hash_file(&args.file)
        .await
        .map_err(|err| err.to_string())?;
    let outcome = client
        .uplink_file(&args.file, &digest, &meta)
        .await
        .map_err(|err| err.to_string())?;

    println!(
        "document_id: {} (deduplicated={}, already_existed={}, indexing_queued={})",
        outcome.receipt.document.id,
        outcome.deduplicated,
        outcome.receipt.already_existed,
        outcome.receipt.indexing_queued
    );
    Ok(())
}

async fn run_serve(args: ServeArgs) -> Result<(), String> {
    init_tracing();

    let data_dir = resolve_data_dir(args.data_dir)?;
    let _instance_lock = acquire_instance_lock(&data_dir).map_err(|err| err.to_string())?;

    let mut security = OriginHostPolicy::loopback();
    for host in &args.allow_hosts {
        security = security
            .with_host(host)
            .map_err(|err| format!("invalid --allow-host '{host}': {err}"))?;
    }
    for origin in &args.allow_origins {
        security = security
            .with_origin(origin)
            .map_err(|err| format!("invalid --allow-origin '{origin}': {err}"))?;
    }

    let bind_addr: SocketAddr = args
        .bind
        .parse()
        .map_err(|err| format!("invalid --bind address '{}': {err}", args.bind))?;

    let db_path = data_dir.join("lattice.db");
    let conn = setup_database(db_path)
        .await
        .map_err(|err| err.to_string())?;

    let settings = match SettingsRepository::new(data_dir.clone()).await {
        Ok(repo) => repo.get_all().await.unwrap_or_default(),
        Err(err) => {
            tracing::warn!(error = %err, "Failed to open settings repository; using defaults");
            Default::default()
        }
    };

    let instance_id = load_or_create_instance_id(&data_dir)?;
    let config = HubConfig {
        instance_id,
        default_vault_sensitivity: args.default_vault_sensitivity,
        security,
        settings: Default::default(),
        staging: None,
        indexer: None,
    };
    let handle = mount_headless_hub(
        conn.database().clone(),
        &settings.llm.ollama_url,
        &settings.llm.model,
        data_dir.clone(),
        config,
    )
    .await?;
    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .map_err(|err| format!("failed to bind {bind_addr}: {err}"))?;

    tracing::info!(
        bind = %bind_addr,
        data_dir = %data_dir.display(),
        default_vault_sensitivity = %args.default_vault_sensitivity,
        "lattice-hub listening"
    );

    let router = handle.router.clone();
    let serve_result = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await;

    // Drain any queued audit rows after in-flight HTTP requests finish.
    handle.shutdown().await;

    serve_result.map_err(|err| format!("HTTP server error: {err}"))
}

async fn run_client_create(args: ClientCreateArgs) -> Result<(), String> {
    let data_dir = resolve_data_dir(args.data_dir)?;
    let conn = open_admin_database(&data_dir).await?;

    if let Some(ref token_file) = args.token_file {
        if token_file.exists() {
            return Err(format!(
                "token file {} already exists; refusing to overwrite",
                token_file.display()
            ));
        }
    }

    let grant = args.preset.into_grant();
    let created = grant_store::create_client(conn.database(), &args.name, &grant)
        .await
        .map_err(|err| err.to_string())?;

    if let Some(token_file) = args.token_file {
        if let Err(err) = write_token_file(&token_file, &created.token) {
            if let Err(revoke_err) =
                grant_store::revoke_client(conn.database(), created.id.as_str()).await
            {
                return Err(format!(
                    "{err} (also failed to revoke orphaned client {}: {revoke_err})",
                    created.id
                ));
            }
            return Err(format!(
                "{err} (revoked newly created client {} so no unusable token remains active)",
                created.id
            ));
        }
        println!(
            "Created hub client {} ({}); token written to {}",
            created.id,
            created.name,
            token_file.display()
        );
    } else {
        println!("id: {}", created.id);
        println!("name: {}", created.name);
        println!("token: {}", created.token);
    }
    Ok(())
}

async fn run_client_revoke(args: ClientRevokeArgs) -> Result<(), String> {
    let data_dir = resolve_data_dir(args.data_dir)?;
    let conn = open_admin_database(&data_dir).await?;

    let revoked = grant_store::revoke_client(conn.database(), &args.id)
        .await
        .map_err(|err| err.to_string())?;
    if revoked {
        println!("Revoked hub client {}", args.id);
    } else {
        println!("No active hub client found with id {}", args.id);
    }
    Ok(())
}

async fn run_client_list(data_dir: Option<PathBuf>) -> Result<(), String> {
    let data_dir = resolve_data_dir(data_dir)?;
    let conn = open_admin_database(&data_dir).await?;

    let clients = grant_store::list_clients(conn.database())
        .await
        .map_err(|err| err.to_string())?;
    if clients.is_empty() {
        println!("No hub clients registered.");
        return Ok(());
    }
    for client in clients {
        let status = match client.revoked_at {
            Some(at) => format!("revoked ({at})"),
            None => "active".to_owned(),
        };
        let ceiling = client.read_ceiling.as_deref().unwrap_or("none");
        println!(
            "{}  {}  [{}]  ceiling={}  caps={}  created={}",
            client.id, client.name, status, ceiling, client.capabilities, client.created_at
        );
    }
    Ok(())
}

async fn run_proposals_list(
    data_dir: Option<PathBuf>,
    state: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
) -> Result<(), String> {
    let data_dir = resolve_data_dir(data_dir)?;
    let conn = open_admin_database(&data_dir).await?;

    let page = proposal_store::list_proposals_page(
        conn.database(),
        state.as_deref(),
        limit,
        cursor.as_deref(),
    )
    .await
    .map_err(|err| err.to_string())?;
    if page.items.is_empty() {
        println!(
            "No matching hub proposals (total_pending={}).",
            page.total_pending
        );
        return Ok(());
    }
    for p in page.items {
        let action = match p.revise_action.as_deref() {
            Some(rev) => format!("revise:{rev}"),
            None => p.proposal_kind,
        };
        let scope = match (&p.scope, &p.vault_name, &p.vault_id) {
            (Some(s), Some(name), _) if s == "space" => format!("space:{name}"),
            (Some(s), None, Some(id)) if s == "space" => format!("space:{id}"),
            (Some(s), _, _) => s.clone(),
            (None, _, _) => "unknown".to_owned(),
        };
        let summary = p
            .statement
            .as_deref()
            .or(p.reason.as_deref())
            .or(p.target_memory_id.as_deref())
            .unwrap_or("");
        println!(
            "{}  [{}]  {}  {}  trust={}  client={}  {}",
            p.id, p.state, action, scope, p.evidence_trust, p.client_name, summary
        );
    }
    println!("total_pending={}", page.total_pending);
    if let Some(next_cursor) = page.next_cursor {
        println!("next_cursor={next_cursor}");
    }
    Ok(())
}

async fn run_proposals_decide(
    data_dir: Option<PathBuf>,
    id: String,
    accept: bool,
) -> Result<(), String> {
    let data_dir = resolve_data_dir(data_dir)?;
    let conn = open_admin_database(&data_dir).await?;

    let decision = if accept {
        proposal_store::accept_proposal(conn.database(), &id).await
    } else {
        proposal_store::reject_proposal(conn.database(), &id).await
    }
    .map_err(|err| err.to_string())?;

    if decision.already_decided {
        println!(
            "Proposal {} was already {} (no change).",
            decision.proposal_id, decision.state
        );
    } else if let Some(mem_id) = decision.memory_id {
        println!(
            "Proposal {} {} (memory_id={}).",
            decision.proposal_id, decision.state, mem_id
        );
    } else {
        println!("Proposal {} {}.", decision.proposal_id, decision.state);
    }
    Ok(())
}

fn write_token_file(path: &Path, token: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
        }
    }

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|err| format!("failed to create token file {}: {err}", path.display()))?;
    writeln!(file, "{token}")
        .and_then(|()| file.flush())
        .map_err(|err| format!("failed to write token file {}: {err}", path.display()))?;
    Ok(())
}

fn resolve_data_dir(explicit: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        return Ok(path);
    }
    dirs::data_local_dir()
        .map(|base| base.join(APP_DATA_DIR_NAME))
        .ok_or_else(|| "could not determine default data directory; pass --data-dir".to_owned())
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut iter = args.into_iter().peekable();
    match iter.peek().map(String::as_str) {
        Some("-h" | "--help" | "help") => Ok(Command::Help),
        Some("serve") => {
            let _ = iter.next();
            parse_serve_args(iter)
        }
        Some("client") => {
            let _ = iter.next();
            parse_client_args(iter)
        }
        Some("proposals") => {
            let _ = iter.next();
            parse_proposals_args(iter)
        }
        Some("uplink-space") => {
            let _ = iter.next();
            parse_uplink_space_args(iter)
        }
        Some("uplink") => {
            let _ = iter.next();
            parse_uplink_args(iter)
        }
        Some("pull-sync") => {
            let _ = iter.next();
            parse_pull_sync_args(iter)
        }
        _ => parse_serve_args(iter),
    }
}

fn parse_uplink_space_args(mut iter: impl Iterator<Item = String>) -> Result<Command, String> {
    let mut data_dir = None;
    let mut space = None;
    let mut remote_vault = None;
    let mut enabled = None;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--data-dir" => data_dir = Some(PathBuf::from(next_value(&mut iter, "--data-dir")?)),
            "--space" => space = Some(next_value(&mut iter, "--space")?),
            "--remote-vault" => remote_vault = Some(next_value(&mut iter, "--remote-vault")?),
            "--enable" => enabled = Some(true),
            "--disable" => enabled = Some(false),
            other => return Err(format!("unknown uplink-space flag '{other}'")),
        }
    }

    Ok(Command::UplinkSpace(UplinkSpaceArgs {
        data_dir,
        space: space.ok_or_else(|| "--space is required".to_owned())?,
        remote_vault,
        enabled: enabled.ok_or_else(|| "expected --enable or --disable".to_owned())?,
    }))
}

fn allow_insecure_http_from_env() -> bool {
    matches!(
        std::env::var("LATTICE_HUB_ALLOW_INSECURE_HTTP").as_deref(),
        Ok("1" | "true" | "TRUE" | "yes")
    )
}

fn parse_uplink_args(mut iter: impl Iterator<Item = String>) -> Result<Command, String> {
    let mut hub_url = None;
    let mut file = None;
    let mut vault = None;
    let mut token_file = None;
    let mut allow_insecure_http = allow_insecure_http_from_env();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--hub" => hub_url = Some(next_value(&mut iter, "--hub")?),
            "--file" => file = Some(PathBuf::from(next_value(&mut iter, "--file")?)),
            "--vault" => vault = Some(next_value(&mut iter, "--vault")?),
            "--token-file" => {
                token_file = Some(PathBuf::from(next_value(&mut iter, "--token-file")?))
            }
            "--allow-insecure-http" => allow_insecure_http = true,
            other => return Err(format!("unknown uplink flag '{other}'")),
        }
    }

    Ok(Command::Uplink(UplinkArgs {
        hub_url: hub_url.ok_or_else(|| "--hub is required".to_owned())?,
        file: file.ok_or_else(|| "--file is required".to_owned())?,
        vault,
        token_file,
        allow_insecure_http,
    }))
}

fn parse_pull_sync_args(mut iter: impl Iterator<Item = String>) -> Result<Command, String> {
    let mut hub_url = None;
    let mut data_dir = None;
    let mut token_file = None;
    let mut disconnect = false;
    let mut allow_insecure_http = allow_insecure_http_from_env();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--hub" => hub_url = Some(next_value(&mut iter, "--hub")?),
            "--data-dir" => data_dir = Some(PathBuf::from(next_value(&mut iter, "--data-dir")?)),
            "--token-file" => {
                token_file = Some(PathBuf::from(next_value(&mut iter, "--token-file")?))
            }
            "--disconnect" => disconnect = true,
            "--allow-insecure-http" => allow_insecure_http = true,
            other => return Err(format!("unknown pull-sync flag '{other}'")),
        }
    }

    Ok(Command::PullSync(PullSyncArgs {
        hub_url: hub_url.ok_or_else(|| "--hub is required".to_owned())?,
        data_dir,
        token_file,
        disconnect,
        allow_insecure_http,
    }))
}

fn next_value(iter: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    iter.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_serve_args(mut iter: impl Iterator<Item = String>) -> Result<Command, String> {
    let mut data_dir = None;
    let mut bind = DEFAULT_BIND_ADDR.to_owned();
    let mut allow_hosts = Vec::new();
    let mut allow_origins = Vec::new();
    let mut default_vault_sensitivity = Sensitivity::Personal;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--data-dir" => data_dir = Some(PathBuf::from(next_value(&mut iter, "--data-dir")?)),
            "--bind" => bind = next_value(&mut iter, "--bind")?,
            "--allow-host" => allow_hosts.push(next_value(&mut iter, "--allow-host")?),
            "--allow-origin" => allow_origins.push(next_value(&mut iter, "--allow-origin")?),
            "--default-vault-sensitivity" => {
                let raw = next_value(&mut iter, "--default-vault-sensitivity")?;
                default_vault_sensitivity = Sensitivity::from_str(&raw)
                    .map_err(|err| format!("invalid --default-vault-sensitivity '{raw}': {err}"))?;
            }
            other => return Err(format!("unknown flag '{other}' (run with --help)")),
        }
    }

    Ok(Command::Serve(ServeArgs {
        data_dir,
        bind,
        allow_hosts,
        allow_origins,
        default_vault_sensitivity,
    }))
}

fn parse_client_args(mut iter: impl Iterator<Item = String>) -> Result<Command, String> {
    let sub = iter
        .next()
        .ok_or_else(|| "expected client subcommand: create, revoke, or list".to_owned())?;
    match sub.as_str() {
        "create" => {
            let mut data_dir = None;
            let mut name = None;
            let mut preset = None;
            let mut token_file = None;
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--data-dir" => {
                        data_dir = Some(PathBuf::from(next_value(&mut iter, "--data-dir")?));
                    }
                    "--name" => name = Some(next_value(&mut iter, "--name")?),
                    "--preset" => {
                        let raw = next_value(&mut iter, "--preset")?;
                        preset = Some(ClientPreset::from_str_name(&raw)?);
                    }
                    "--token-file" => {
                        token_file = Some(PathBuf::from(next_value(&mut iter, "--token-file")?));
                    }
                    other => return Err(format!("unknown client create flag '{other}'")),
                }
            }
            Ok(Command::ClientCreate(ClientCreateArgs {
                data_dir,
                name: name.ok_or_else(|| "--name is required".to_owned())?,
                preset: preset.ok_or_else(|| "--preset is required".to_owned())?,
                token_file,
            }))
        }
        "revoke" => {
            let mut data_dir = None;
            let mut id = None;
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--data-dir" => {
                        data_dir = Some(PathBuf::from(next_value(&mut iter, "--data-dir")?));
                    }
                    "--id" => id = Some(next_value(&mut iter, "--id")?),
                    other => return Err(format!("unknown client revoke flag '{other}'")),
                }
            }
            Ok(Command::ClientRevoke(ClientRevokeArgs {
                data_dir,
                id: id.ok_or_else(|| "--id is required".to_owned())?,
            }))
        }
        "list" => {
            let mut data_dir = None;
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--data-dir" => {
                        data_dir = Some(PathBuf::from(next_value(&mut iter, "--data-dir")?));
                    }
                    other => return Err(format!("unknown client list flag '{other}'")),
                }
            }
            Ok(Command::ClientList { data_dir })
        }
        other => Err(format!(
            "unknown client subcommand '{other}' (expected create, revoke, or list)"
        )),
    }
}

fn parse_proposals_args(mut iter: impl Iterator<Item = String>) -> Result<Command, String> {
    let sub = iter
        .next()
        .ok_or_else(|| "expected proposals subcommand: list, accept, or reject".to_owned())?;
    match sub.as_str() {
        "list" => {
            let mut data_dir = None;
            let mut state = None;
            let mut limit = None;
            let mut cursor = None;
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--data-dir" => {
                        data_dir = Some(PathBuf::from(next_value(&mut iter, "--data-dir")?));
                    }
                    "--state" => {
                        state = Some(next_value(&mut iter, "--state")?);
                    }
                    "--limit" => {
                        let raw = next_value(&mut iter, "--limit")?;
                        limit = Some(
                            raw.parse::<u32>()
                                .map_err(|err| format!("invalid --limit '{raw}': {err}"))?,
                        );
                    }
                    "--cursor" => {
                        cursor = Some(next_value(&mut iter, "--cursor")?);
                    }
                    other => return Err(format!("unknown proposals list flag '{other}'")),
                }
            }
            Ok(Command::ProposalsList {
                data_dir,
                state,
                limit,
                cursor,
            })
        }
        "accept" | "reject" => {
            let accept = sub == "accept";
            let mut data_dir = None;
            let mut id = None;
            while let Some(arg) = iter.next() {
                match arg.as_str() {
                    "--data-dir" => {
                        data_dir = Some(PathBuf::from(next_value(&mut iter, "--data-dir")?));
                    }
                    "--id" => id = Some(next_value(&mut iter, "--id")?),
                    other => return Err(format!("unknown proposals {sub} flag '{other}'")),
                }
            }
            Ok(Command::ProposalsDecide {
                data_dir,
                id: id.ok_or_else(|| "--id is required".to_owned())?,
                accept,
            })
        }
        other => Err(format!(
            "unknown proposals subcommand '{other}' (expected list, accept, or reject)"
        )),
    }
}

fn print_usage() {
    println!(
        "Usage:
  lattice-hub [serve] [--data-dir <path>] [--bind <addr>] [--allow-host <host>]...
                      [--allow-origin <origin>]...
                      [--default-vault-sensitivity <public|personal|sensitive|restricted>]
  lattice-hub client create --name <name> --preset <owner|builder|spoke|spoke-sync>
                            [--data-dir <path>] [--token-file <path>]
  lattice-hub client revoke --id <id> [--data-dir <path>]
  lattice-hub client list [--data-dir <path>]
  lattice-hub proposals list [--state <pending|accepted|rejected>] [--limit <n>]
                             [--cursor <token>] [--data-dir <path>]
  lattice-hub proposals accept --id <id> [--data-dir <path>]
  lattice-hub proposals reject --id <id> [--data-dir <path>]
  lattice-hub uplink-space --space <local_id> [--remote-vault <hub_vault_id>]
                           --enable|--disable [--data-dir <path>]
  lattice-hub uplink --hub <url> --file <path> [--vault <id>] [--token-file <path>]
                     [--allow-insecure-http]
  lattice-hub pull-sync --hub <url> [--data-dir <path>] [--token-file <path>] [--disconnect]
                        [--allow-insecure-http]"
    );
}
