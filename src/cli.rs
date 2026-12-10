use std::io;
use std::io::IsTerminal;
use std::io::Write;
use std::process::Command;
use std::thread;
use std::time::Duration;

use clap::Parser;
use clap::Subcommand;
use serde_json::Value;

use crate::client::Client;
use crate::client::DeliveryPayload;
use crate::config;
use crate::config::Config;
use crate::error::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Human,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetEnv {
    Default,
    Staging,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PostCreate {
    None,
    Clone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeleteConfirmation {
    Prompt,
    Skip,
}

#[derive(Parser)]
#[command(
    name = "amendable",
    about = "Create and use Amendable Git repositories from the command line.",
    version,
    arg_required_else_help = true
)]
struct Cli {
    /// Internal: talk to the Amendable staging server.
    #[arg(long, global = true, hide = true)]
    staging: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Open a browser grant and store an access token.
    Login {
        /// Label shown on the grant page. Defaults to this machine.
        #[arg(long)]
        hostname: Option<String>,
        /// How often to poll for the grant.
        #[arg(long, default_value_t = 2.0)]
        poll_seconds: f64,
    },
    /// Remove the stored access token.
    Logout,
    /// Show the stored username and current usage.
    Whoami {
        #[arg(long)]
        json: bool,
    },
    /// Show repository, storage, and transfer usage.
    Usage {
        #[arg(long)]
        json: bool,
    },
    #[command(
        name = "git-credential",
        about = "Git credential helper",
        long_about = "Git credential helper. Configure with:\ngit config --global credential.https://amendable.io.helper '!amendable git-credential'"
    )]
    GitCredential {
        /// Action appended by Git. `get` prints username and password.
        action: Option<String>,
    },
    /// Exchange an OIDC ID token for a short-lived Amendable access token.
    #[command(name = "oidc-exchange")]
    OidcExchange {
        /// OIDC ID token from GitHub Actions, GitLab, or another issuer.
        #[arg(long)]
        id_token: String,
        #[arg(long)]
        json: bool,
    },
    /// Create, list, clone, and delete repositories.
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Repo {
        #[command(subcommand)]
        command: RepoCommand,
    },
    /// Create and list access tokens.
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
    /// Create, ping, and inspect webhooks.
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Webhook {
        #[command(subcommand)]
        command: WebhookCommand,
    },
}

#[derive(Subcommand)]
enum RepoCommand {
    /// List repositories the current token can see.
    List {
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Create a repository. Needs the API_REPOS_WRITE grant (or ALL).")]
    Create {
        /// Repository name (lowercase, hyphens, underscores).
        name: String,
        #[arg(short, long)]
        description: Option<String>,
        /// Verified BYO bucket id. Optional.
        #[arg(long)]
        storage_bucket_id: Option<String>,
        /// Clone into ./NAME after create.
        #[arg(long)]
        clone: bool,
        #[arg(long)]
        json: bool,
    },
    /// Show one repository.
    Get {
        /// NAME or owner/NAME.
        name: String,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Delete a repository. Needs API_REPOS_WRITE (or ALL).")]
    Delete {
        /// NAME or owner/NAME.
        name: String,
        #[arg(short = 'y', long)]
        yes: bool,
    },
    /// Clone a repository over HTTPS using your stored token.
    Clone {
        /// NAME or owner/NAME.
        name: String,
        /// Target directory.
        directory: Option<String>,
    },
    /// Print the HTTPS clone URL.
    Url {
        /// NAME or owner/NAME.
        name: String,
    },
}

#[derive(Subcommand)]
enum TokenCommand {
    #[command(about = "List access tokens. Needs ALL + ALL_REPO on the calling token.")]
    List {
        #[arg(long)]
        json: bool,
    },
    /// Create an access token. The secret is printed once.
    Create {
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "ALL_REPO", help = "ALL_REPO or SELECTED_REPO.")]
        scope: String,
        #[arg(
            long,
            default_value = "ALL",
            help = "Comma-separated grants. Example: GIT_HTTP_READ,GIT_HTTP_WRITE,API_REPOS_WRITE."
        )]
        grants: String,
        #[arg(long, help = "Comma-separated repo UUIDs for SELECTED_REPO.")]
        repository_ids: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Delete an access token.
    Delete { token_id: String },
}

#[derive(Subcommand)]
enum WebhookCommand {
    /// List account webhooks.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Create a webhook. The signing secret is printed once.
    Create {
        url: String,
        /// Comma-separated: push,create,delete,ping.
        #[arg(long, default_value = "push")]
        events: String,
        #[arg(long)]
        json: bool,
    },
    /// Send a ping event so you can verify HMAC and connectivity.
    Ping {
        webhook_id: String,
        #[arg(long)]
        json: bool,
    },
    /// List recent deliveries.
    Deliveries {
        webhook_id: String,
        #[arg(long)]
        include_payload: bool,
        #[arg(long)]
        json: bool,
    },
    /// Delete a webhook.
    Delete { webhook_id: String },
}

pub(crate) fn try_run() -> Result<(), Error> {
    let cli = Cli::parse();
    execute(cli)
}

fn execute(cli: Cli) -> Result<(), Error> {
    let target = if cli.staging {
        TargetEnv::Staging
    } else {
        TargetEnv::Default
    };
    match cli.command {
        Commands::Login {
            hostname,
            poll_seconds,
        } => login(target, hostname, poll_seconds),
        Commands::Logout => logout(target),
        Commands::Whoami { json } | Commands::Usage { json } => whoami(
            target,
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        Commands::GitCredential { action } => git_credential(target, action.as_deref()),
        Commands::OidcExchange { id_token, json } => oidc_exchange(
            target,
            &id_token,
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        Commands::Repo { command } => execute_repo(target, command),
        Commands::Token { command } => execute_token(target, command),
        Commands::Webhook { command } => execute_webhook(target, command),
    }
}

fn execute_repo(target: TargetEnv, command: RepoCommand) -> Result<(), Error> {
    match command {
        RepoCommand::List { json } => repo_list(
            target,
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        RepoCommand::Create {
            name,
            description,
            storage_bucket_id,
            clone,
            json,
        } => repo_create(
            target,
            &name,
            description.as_deref(),
            storage_bucket_id.as_deref(),
            if clone {
                PostCreate::Clone
            } else {
                PostCreate::None
            },
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        RepoCommand::Get { name, json } => repo_get(
            target,
            &name,
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        RepoCommand::Delete { name, yes } => repo_delete(
            target,
            &name,
            if yes {
                DeleteConfirmation::Skip
            } else {
                DeleteConfirmation::Prompt
            },
        ),
        RepoCommand::Clone { name, directory } => repo_clone(target, &name, directory.as_deref()),
        RepoCommand::Url { name } => repo_url(target, &name),
    }
}

fn execute_token(target: TargetEnv, command: TokenCommand) -> Result<(), Error> {
    match command {
        TokenCommand::List { json } => token_list(
            target,
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        TokenCommand::Create {
            name,
            scope,
            grants,
            repository_ids,
            json,
        } => token_create(
            target,
            name.as_deref(),
            &scope,
            &grants,
            repository_ids.as_deref(),
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        TokenCommand::Delete { token_id } => token_delete(target, &token_id),
    }
}

fn execute_webhook(target: TargetEnv, command: WebhookCommand) -> Result<(), Error> {
    match command {
        WebhookCommand::List { json } => webhook_list(
            target,
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        WebhookCommand::Create { url, events, json } => webhook_create(
            target,
            &url,
            &events,
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        WebhookCommand::Ping { webhook_id, json } => webhook_ping(
            target,
            &webhook_id,
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        WebhookCommand::Deliveries {
            webhook_id,
            include_payload,
            json,
        } => webhook_deliveries(
            target,
            &webhook_id,
            if include_payload {
                DeliveryPayload::Include
            } else {
                DeliveryPayload::Omit
            },
            if json {
                OutputFormat::Json
            } else {
                OutputFormat::Human
            },
        ),
        WebhookCommand::Delete { webhook_id } => webhook_delete(target, &webhook_id),
    }
}

fn load_config(target: TargetEnv) -> Result<Config, Error> {
    match target {
        TargetEnv::Default => Config::load(),
        TargetEnv::Staging => Config::load_staging(),
    }
}

fn login(target: TargetEnv, hostname: Option<String>, poll_seconds: f64) -> Result<(), Error> {
    let delay = parse_poll_delay(poll_seconds)?;
    let mut cfg = load_config(target)?;
    let host = hostname.unwrap_or_else(current_hostname);
    let client = Client::new(&cfg.api_url, cfg.token.as_deref())?;
    let session = client.create_auth_session(&host)?;
    let auth_url = required_str(&session, "auth_url")?;
    let code = required_str(&session, "code")?;
    let session_id = required_str(&session, "id")?;
    let secret_token = required_str(&session, "secret_token")?;
    write_stdout(|out| {
        writeln!(out, "Compare this code with the page in your browser:")?;
        writeln!(out, "  {code}")?;
        writeln!(out, "Grant URL: {auth_url}")
    })?;
    let _ = open::that(&auth_url);
    write_stdout(|out| writeln!(out, "Waiting for you to grant access..."))?;
    loop {
        thread::sleep(delay);
        let result = client.poll_auth_session(&session_id, &secret_token)?;
        if let Some(token) = result.get("token").and_then(Value::as_str) {
            cfg.token = Some(token.to_string());
            if let Some(username) = result
                .get("repositories")
                .and_then(Value::as_array)
                .and_then(|repos| repos.first())
                .and_then(Value::as_str)
                .and_then(|first| first.split_once('/'))
                .map(|(username, _)| username)
            {
                cfg.username = Some(username.to_string());
            }
            cfg.save()?;
            let saved_path = config::config_path();
            write_stdout(|out| {
                writeln!(out, "Logged in. Token saved to {}", saved_path.display())?;
                if let Some(username) = &cfg.username {
                    writeln!(out, "Username: {username}")?;
                }
                Ok(())
            })?;
            return Ok(());
        }
    }
}

fn logout(target: TargetEnv) -> Result<(), Error> {
    let mut cfg = load_config(target)?;
    cfg.token = None;
    cfg.save()?;
    let saved_path = config::config_path();
    write_stdout(|out| {
        writeln!(
            out,
            "Logged out. {} no longer has a token.",
            saved_path.display()
        )
    })
}

fn whoami(target: TargetEnv, format: OutputFormat) -> Result<(), Error> {
    let mut cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let usage = client.get_usage()?;
    let username = infer_username(&mut cfg, &client)?;
    let payload = serde_json::json!({
        "username": username,
        "usage": usage,
    });
    if format == OutputFormat::Json {
        return print_json(&payload);
    }
    let display_user = username
        .as_deref()
        .unwrap_or("(unknown until you create a repository)");
    write_stdout(|out| {
        writeln!(out, "API: {}", cfg.api_url)?;
        writeln!(out, "Username: {display_user}")?;
        write_quota(out, "Repos", &usage["repos"], "")?;
        write_quota(out, "Storage", &usage["storage_bytes"], " bytes")?;
        write_quota(
            out,
            "Transfer this month",
            &usage["transfer_bytes"],
            " bytes",
        )
    })
}

fn git_credential(target: TargetEnv, action: Option<&str>) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let token = cfg.require_token()?;
    let action = action.unwrap_or("").trim().to_ascii_lowercase();
    if action != "get" {
        // Git also sends "store" and "erase". Ignore them.
        return Ok(());
    }
    io::copy(&mut io::stdin().lock(), &mut io::sink())?;
    let username = cfg.username.as_deref().unwrap_or("amendable");
    write_stdout(|out| write!(out, "username={username}\npassword={token}\n\n"))
}

fn oidc_exchange(target: TargetEnv, id_token: &str, format: OutputFormat) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, None)?;
    let payload = client.exchange_oidc_token(id_token)?;
    if format == OutputFormat::Json {
        return print_json(&payload);
    }
    let token = required_str(&payload, "token")?;
    write_stdout(|out| {
        writeln!(out, "{token}")?;
        if let Some(expires) = payload.get("expires_at").and_then(Value::as_str) {
            writeln!(out, "expires_at: {expires}")?;
        }
        Ok(())
    })
}

fn repo_list(target: TargetEnv, format: OutputFormat) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let payload = client.list_repositories()?;
    if format == OutputFormat::Json {
        return print_json(&payload);
    }
    let repos = payload
        .get("repositories")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if repos.is_empty() {
        return write_stdout(|out| {
            writeln!(
                out,
                "No repositories yet. Create one with `amendable repo create`."
            )
        });
    }
    let rows: Vec<Vec<String>> = repos
        .iter()
        .map(|repo| {
            let username = repo.get("username").and_then(Value::as_str).unwrap_or("");
            let name = repo.get("name").and_then(Value::as_str).unwrap_or("");
            let active = if repo.get("active").and_then(Value::as_bool).unwrap_or(false) {
                "yes"
            } else {
                "no"
            };
            let source = repo
                .get("storage_source")
                .and_then(Value::as_str)
                .unwrap_or("platform");
            vec![
                format!("{username}/{name}"),
                active.to_string(),
                source.to_string(),
            ]
        })
        .collect();
    write_stdout(|out| write_table(out, &["NAME", "ACTIVE", "STORAGE"], &rows))
}

fn repo_create(
    target: TargetEnv,
    name: &str,
    description: Option<&str>,
    storage_bucket_id: Option<&str>,
    post_create: PostCreate,
    format: OutputFormat,
) -> Result<(), Error> {
    let mut cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let repo = client.create_repository(name, description, storage_bucket_id)?;
    if let Some(username) = repo.get("username").and_then(Value::as_str) {
        cfg.username = Some(username.to_string());
        cfg.save()?;
    }
    match format {
        OutputFormat::Json => print_json(&repo)?,
        OutputFormat::Human => {
            let username = required_str(&repo, "username")?;
            let repo_name = required_str(&repo, "name")?;
            let url = config::git_clone_url(&cfg.app_url, &username, &repo_name);
            write_stdout(|out| {
                writeln!(out, "Created {username}/{repo_name}")?;
                writeln!(out, "Clone: {url}")
            })?;
        }
    }
    if post_create == PostCreate::Clone {
        let username = required_str(&repo, "username")?;
        let repo_name = required_str(&repo, "name")?;
        clone_repo(&cfg, &username, &repo_name, None)?;
    }
    Ok(())
}

fn repo_get(target: TargetEnv, name: &str, format: OutputFormat) -> Result<(), Error> {
    let mut cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let (owner, repo_name) = resolve_repo_ref(name, &mut cfg, &client)?;
    let repo = client.get_repository(&owner, &repo_name)?;
    if format == OutputFormat::Json {
        return print_json(&repo);
    }
    let username = required_str(&repo, "username")?;
    let repo_name = required_str(&repo, "name")?;
    let url = config::git_clone_url(&cfg.app_url, &username, &repo_name);
    let active = repo
        .get("active")
        .map_or_else(|| "null".to_string(), ToString::to_string);
    let storage = repo
        .get("storage_source")
        .and_then(Value::as_str)
        .unwrap_or("null");
    write_stdout(|out| {
        writeln!(out, "{username}/{repo_name}")?;
        writeln!(out, "Active: {active}")?;
        writeln!(out, "Storage: {storage}")?;
        writeln!(out, "Clone: {url}")
    })
}

fn repo_delete(
    target: TargetEnv,
    name: &str,
    confirmation: DeleteConfirmation,
) -> Result<(), Error> {
    let mut cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let (owner, repo_name) = resolve_repo_ref(name, &mut cfg, &client)?;
    if confirmation == DeleteConfirmation::Prompt {
        confirm_delete(&owner, &repo_name)?;
    }
    client.delete_repository(&owner, &repo_name)?;
    write_stdout(|out| writeln!(out, "Deleted {owner}/{repo_name}"))
}

fn repo_clone(target: TargetEnv, name: &str, directory: Option<&str>) -> Result<(), Error> {
    let mut cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let (owner, repo_name) = resolve_repo_ref(name, &mut cfg, &client)?;
    clone_repo(&cfg, &owner, &repo_name, directory)
}

fn repo_url(target: TargetEnv, name: &str) -> Result<(), Error> {
    let mut cfg = load_config(target)?;
    let (owner, repo_name) = if let Some((owner, repo_name)) = name.split_once('/') {
        (owner.to_string(), repo_name.to_string())
    } else {
        let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
        resolve_repo_ref(name, &mut cfg, &client)?
    };
    let url = config::git_clone_url(&cfg.app_url, &owner, &repo_name);
    write_stdout(|out| writeln!(out, "{url}"))
}

fn token_list(target: TargetEnv, format: OutputFormat) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let payload = client.list_access_tokens()?;
    if format == OutputFormat::Json {
        return print_json(&payload);
    }
    let rows: Vec<Vec<String>> = payload
        .get("access_tokens")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|item| {
            let grants = match item.get("grants") {
                Some(Value::Array(values)) => values
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
                _ => String::new(),
            };
            vec![
                item.get("id").and_then(Value::as_str).unwrap_or("").into(),
                item.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                item.get("scope")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                grants,
            ]
        })
        .collect();
    write_stdout(|out| write_table(out, &["ID", "NAME", "SCOPE", "GRANTS"], &rows))
}

fn token_create(
    target: TargetEnv,
    name: Option<&str>,
    scope: &str,
    grants: &str,
    repository_ids: Option<&str>,
    format: OutputFormat,
) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let grant_list = split_csv(grants);
    let repo_ids = repository_ids.map(split_csv);
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let created = client.create_access_token(name, scope, &grant_list, repo_ids.as_deref())?;
    if format == OutputFormat::Json {
        return print_json(&created);
    }
    let token_id = required_str(&created, "id")?;
    write_stdout(|out| {
        writeln!(out, "Created token {token_id}")?;
        if let Some(token) = created.get("token").and_then(Value::as_str) {
            writeln!(out, "Secret (shown once):")?;
            writeln!(out, "{token}")?;
        }
        Ok(())
    })
}

fn token_delete(target: TargetEnv, token_id: &str) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    client.delete_access_token(token_id)?;
    write_stdout(|out| writeln!(out, "Deleted {token_id}"))
}

fn webhook_list(target: TargetEnv, format: OutputFormat) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let payload = client.list_webhooks()?;
    if format == OutputFormat::Json {
        return print_json(&payload);
    }
    let rows: Vec<Vec<String>> = payload
        .get("webhooks")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|hook| {
            let events = match hook.get("events") {
                Some(Value::Array(values)) => values
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
                _ => String::new(),
            };
            let active = if hook.get("active").and_then(Value::as_bool).unwrap_or(false) {
                "yes"
            } else {
                "no"
            };
            vec![
                hook.get("id").and_then(Value::as_str).unwrap_or("").into(),
                hook.get("url").and_then(Value::as_str).unwrap_or("").into(),
                events,
                active.into(),
            ]
        })
        .collect();
    write_stdout(|out| write_table(out, &["ID", "URL", "EVENTS", "ACTIVE"], &rows))
}

fn webhook_create(
    target: TargetEnv,
    url: &str,
    events: &str,
    format: OutputFormat,
) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let event_list = split_csv(events);
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let created = client.create_webhook(url, &event_list)?;
    if format == OutputFormat::Json {
        return print_json(&created);
    }
    let webhook_id = required_str(&created, "id")?;
    write_stdout(|out| {
        writeln!(out, "Created webhook {webhook_id}")?;
        if let Some(secret) = created.get("secret").and_then(Value::as_str) {
            writeln!(out, "Signing secret (shown once):")?;
            writeln!(out, "{secret}")?;
        }
        Ok(())
    })
}

fn webhook_ping(target: TargetEnv, webhook_id: &str, format: OutputFormat) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let payload = client.ping_webhook(webhook_id)?;
    if format == OutputFormat::Json {
        return print_json(&payload);
    }
    let delivery_id = required_str(&payload, "delivery_id")?;
    write_stdout(|out| writeln!(out, "Ping queued. delivery_id={delivery_id}"))
}

fn webhook_deliveries(
    target: TargetEnv,
    webhook_id: &str,
    include_payload: DeliveryPayload,
    format: OutputFormat,
) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    let payload = client.list_webhook_deliveries(webhook_id, include_payload)?;
    if format == OutputFormat::Json {
        return print_json(&payload);
    }
    let rows: Vec<Vec<String>> = payload
        .get("deliveries")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|row| {
            vec![
                row.get("id").and_then(Value::as_str).unwrap_or("").into(),
                row.get("event_type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                row.get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                row.get("response_code")
                    .map(|v| match v {
                        Value::Null => String::new(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default(),
            ]
        })
        .collect();
    write_stdout(|out| write_table(out, &["ID", "TYPE", "STATUS", "HTTP"], &rows))
}

fn webhook_delete(target: TargetEnv, webhook_id: &str) -> Result<(), Error> {
    let cfg = load_config(target)?;
    let client = Client::new(&cfg.api_url, Some(cfg.require_token()?))?;
    client.delete_webhook(webhook_id)?;
    write_stdout(|out| writeln!(out, "Deleted {webhook_id}"))
}

fn clone_repo(
    cfg: &Config,
    username: &str,
    name: &str,
    directory: Option<&str>,
) -> Result<(), Error> {
    let url = config::git_clone_url(&cfg.app_url, username, name);
    let token = cfg.require_token()?;
    let mut parsed = reqwest::Url::parse(&url).map_err(|err| Error::message(err.to_string()))?;
    parsed
        .set_username(username)
        .map_err(|()| Error::message(format!("cannot attach credentials to clone URL {url}")))?;
    parsed
        .set_password(Some(token))
        .map_err(|()| Error::message(format!("cannot attach credentials to clone URL {url}")))?;
    let mut args = vec!["clone".to_string(), parsed.to_string()];
    if let Some(directory) = directory {
        args.push(directory.to_string());
    }
    let status = Command::new("git").args(&args).status()?;
    if !status.success() {
        return Err(Error::Git(status.code().unwrap_or(1)));
    }
    let target = directory.unwrap_or(name);
    let set_url_status = Command::new("git")
        .args(["-C", target, "remote", "set-url", "origin", &url])
        .status()?;
    if !set_url_status.success() {
        return Err(Error::Git(set_url_status.code().unwrap_or(1)));
    }
    let _ = Command::new("git")
        .args([
            "-C",
            target,
            "config",
            "credential.helper",
            "!amendable git-credential",
        ])
        .status();
    Ok(())
}

fn resolve_repo_ref(
    value: &str,
    cfg: &mut Config,
    client: &Client,
) -> Result<(String, String), Error> {
    if let Some((owner, name)) = value.split_once('/') {
        return Ok((owner.to_string(), name.to_string()));
    }
    let username = infer_username(cfg, client)?;
    parse_repo(value, username.as_deref())
}

fn infer_username(cfg: &mut Config, client: &Client) -> Result<Option<String>, Error> {
    if let Some(username) = &cfg.username {
        return Ok(Some(username.clone()));
    }
    let payload = client.list_repositories()?;
    let repos = payload
        .get("repositories")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if let Some(username) = repos
        .first()
        .and_then(|repo| repo.get("username"))
        .and_then(Value::as_str)
    {
        cfg.username = Some(username.to_string());
        cfg.save()?;
        return Ok(cfg.username.clone());
    }
    Ok(None)
}

fn parse_repo(value: &str, username: Option<&str>) -> Result<(String, String), Error> {
    if let Some((owner, name)) = value.split_once('/') {
        return Ok((owner.to_string(), name.to_string()));
    }
    match username {
        Some(username) => Ok((username.to_string(), value.to_string())),
        None => Err(Error::message(
            "Pass owner/name, or set a username with `amendable login`.",
        )),
    }
}

fn parse_poll_delay(poll_seconds: f64) -> Result<Duration, Error> {
    Duration::try_from_secs_f64(poll_seconds).map_err(|_| {
        Error::message(format!(
            "invalid --poll-seconds value: {poll_seconds} (must be a finite non-negative number)"
        ))
    })
}

fn confirm_delete(owner: &str, repo_name: &str) -> Result<(), Error> {
    if !io::stdin().is_terminal() {
        return Err(Error::message(format!(
            "Delete {owner}/{repo_name}? Pass --yes to confirm."
        )));
    }
    {
        let mut stderr = io::stderr().lock();
        write!(stderr, "Delete {owner}/{repo_name}? [y/N] ")?;
        stderr.flush()?;
    }
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let trimmed = line.trim();
    if trimmed.eq_ignore_ascii_case("y") || trimmed.eq_ignore_ascii_case("yes") {
        Ok(())
    } else {
        Err(Error::Aborted)
    }
}

fn write_stdout(
    write_fn: impl FnOnce(&mut io::StdoutLock<'_>) -> io::Result<()>,
) -> Result<(), Error> {
    let mut stdout = io::stdout().lock();
    match write_fn(&mut stdout) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(Error::Io(err)),
    }
}

fn print_json(payload: &Value) -> Result<(), Error> {
    let formatted = serde_json::to_string_pretty(payload)?;
    write_stdout(|out| writeln!(out, "{formatted}"))
}

fn write_table(out: &mut impl Write, headers: &[&str], rows: &[Vec<String>]) -> io::Result<()> {
    let mut widths: Vec<usize> = headers.iter().map(|header| header.len()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if let Some(width) = widths.get_mut(i) {
                *width = (*width).max(cell.len());
            }
        }
    }
    write_row(out, headers.iter().copied(), &widths)?;
    for row in rows {
        write_row(out, row.iter().map(String::as_str), &widths)?;
    }
    Ok(())
}

fn write_row<'a>(
    out: &mut impl Write,
    cells: impl Iterator<Item = &'a str>,
    widths: &[usize],
) -> io::Result<()> {
    for (i, cell) in cells.enumerate() {
        if i > 0 {
            write!(out, "  ")?;
        }
        let width = widths.get(i).copied().unwrap_or(0);
        write!(out, "{cell:<width$}")?;
    }
    writeln!(out)
}

fn write_quota(out: &mut impl Write, label: &str, value: &Value, unit: &str) -> io::Result<()> {
    let used = value
        .get("used")
        .map_or_else(|| "0".to_string(), value_to_display);
    match value.get("quota") {
        Some(Value::Null) | None => writeln!(out, "{label}: {used}{unit}"),
        Some(quota) => writeln!(out, "{label}: {used}{unit} / {}", value_to_display(quota)),
    }
}

fn value_to_display(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

fn required_str(payload: &Value, key: &str) -> Result<String, Error> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| Error::message(format!("missing field {key} in API response")))
}

fn split_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn current_hostname() -> String {
    hostname::get()
        .ok()
        .and_then(|value| value.into_string().ok())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_poll_delay_rejects_non_finite_and_negative_values() {
        assert_eq!(
            parse_poll_delay(0.5).expect("valid positive seconds"),
            Duration::from_millis(500),
            "finite positive seconds should convert cleanly"
        );
        assert_eq!(
            parse_poll_delay(0.0).expect("zero seconds"),
            Duration::ZERO,
            "zero seconds should be allowed"
        );
        assert!(
            parse_poll_delay(-1.0).is_err(),
            "negative poll interval must return an error"
        );
        assert!(
            parse_poll_delay(f64::NAN).is_err(),
            "NaN poll interval must return an error rather than panicking"
        );
        assert!(
            parse_poll_delay(f64::INFINITY).is_err(),
            "infinite poll interval must return an error rather than panicking"
        );
    }

    #[test]
    fn parse_repo_prefers_explicit_owner_and_requires_fallback_otherwise() {
        assert_eq!(
            parse_repo("alice/demo", Some("bob")).expect("explicit owner"),
            ("alice".to_string(), "demo".to_string()),
            "explicit owner/name overrides default username"
        );
        assert_eq!(
            parse_repo("demo", Some("bob")).expect("inferred owner"),
            ("bob".to_string(), "demo".to_string()),
            "bare name uses default username"
        );
        assert!(
            parse_repo("demo", None).is_err(),
            "bare name without username should error"
        );
    }

    #[test]
    fn split_csv_trims_and_skips_empty_entries() {
        assert_eq!(
            split_csv(" push , , ping,create "),
            vec!["push", "ping", "create"],
            "whitespace and empty segments should be filtered out"
        );
    }

    #[test]
    fn write_table_aligns_columns_to_widest_cell() {
        let mut buf = Vec::new();
        let rows = vec![
            vec!["demo/a".to_string(), "yes".to_string()],
            vec!["demo/longer-name".to_string(), "no".to_string()],
        ];
        write_table(&mut buf, &["NAME", "ACTIVE"], &rows).expect("write table");
        let output = String::from_utf8(buf).expect("utf8");
        assert_eq!(
            output,
            "NAME              ACTIVE\ndemo/a            yes   \ndemo/longer-name  no    \n",
            "columns should align to widest header or cell"
        );
    }
}
