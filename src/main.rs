use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Arg, ArgAction};
use cli_engine::{
    BuildInfo, Cli, CliConfig, CliCoreError, CommandResult, CommandSpec, GroupSpec, Module, Result,
    RuntimeCommandSpec, RuntimeGroupSpec,
};
use serde_json::{Map, Value, json};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const BASE: &str = "https://api005.dnshe.com/index.php?m=domain_hub";

// ---------------------------------------------------------------------------
// Local config (~/.config/dnshe-tool/config.json)
// ---------------------------------------------------------------------------

fn config_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".config").join("dnshe-tool")
}

fn config_file() -> PathBuf {
    config_dir().join("config.json")
}

fn load_config() -> Map<String, Value> {
    std::fs::read_to_string(config_file())
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn save_config(data: &Map<String, Value>) -> Result<()> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| CliCoreError::Message(format!("Cannot create config directory: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }

    let path = config_file();
    let text = serde_json::to_string_pretty(data)
        .map_err(|e| CliCoreError::Message(format!("Cannot serialize config: {e}")))?;
    std::fs::write(&path, text)
        .map_err(|e| CliCoreError::Message(format!("Cannot write config file: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| CliCoreError::Message(format!("Cannot set config permissions: {e}")))?;
    }
    Ok(())
}

fn config_value(config: &Map<String, Value>, key: &str) -> Option<String> {
    config
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn credential(env_name: &str, config_key: &str) -> Option<String> {
    std::env::var(env_name)
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| config_value(&load_config(), config_key))
}

fn credentials() -> Result<(String, String)> {
    let api_key = credential("DNSHE_API_KEY", "apiKey");
    let api_secret = credential("DNSHE_API_SECRET", "apiSecret");

    match (api_key, api_secret) {
        (Some(key), Some(secret)) => Ok((key, secret)),
        _ => Err(CliCoreError::Message(
            "Not logged in. Run: dnshe-tool auth login".to_owned(),
        )),
    }
}

fn prompt(question: &str) -> Result<String> {
    print!("{question}");
    let _ = io::stdout().flush();
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|e| CliCoreError::Message(format!("Cannot read input: {e}")))?;
    Ok(line.trim().to_owned())
}

fn parse_data(value: Option<String>) -> Result<Option<Value>> {
    match value {
        None => Ok(None),
        Some(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|_| CliCoreError::Message("--data must contain valid JSON".to_owned())),
    }
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

type Args = Map<String, Value>;

fn arg(args: &Args, key: &str) -> Option<String> {
    match args.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn flag(args: &Args, key: &str) -> bool {
    matches!(args.get(key), Some(Value::Bool(true)))
}

fn required(args: &Args, key: &str) -> Result<String> {
    arg(args, key).ok_or_else(|| CliCoreError::Message(format!("Missing --{key}")))
}

fn str_flag(name: &'static str) -> Arg {
    Arg::new(name).long(name).num_args(1)
}

fn bool_flag(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .action(ArgAction::SetTrue)
        .help(help)
}

// ---------------------------------------------------------------------------
// HTTP client
// ---------------------------------------------------------------------------

async fn api(
    endpoint: &str,
    action: Option<&str>,
    params: Vec<(&str, Option<String>)>,
    method: reqwest::Method,
    body: Option<Value>,
    auth: bool,
    headers: Vec<(&str, String)>,
) -> Result<Value> {
    let mut url = reqwest::Url::parse(BASE)
        .map_err(|e| CliCoreError::Message(format!("Invalid base URL: {e}")))?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("endpoint", endpoint);
        if let Some(action) = action {
            query.append_pair("action", action);
        }
        for (key, value) in params {
            if let Some(value) = value {
                query.append_pair(key, &value);
            }
        }
    }

    let client = reqwest::Client::new();
    let mut request = client.request(method, url);

    if auth {
        let (key, secret) = credentials()?;
        request = request.header("X-API-Key", key).header("X-API-Secret", secret);
    }
    for (name, value) in headers {
        request = request.header(name, value);
    }
    if let Some(body) = body {
        request = request.json(&body);
    }

    let response = request
        .send()
        .await
        .map_err(|e| CliCoreError::Message(format!("Request failed: {e}")))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| CliCoreError::Message(format!("Cannot read response: {e}")))?;

    if !status.is_success() {
        return Err(CliCoreError::Message(format!(
            "HTTP {}: {text}",
            status.as_u16()
        )));
    }

    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

fn no_auth(spec: CommandSpec) -> CommandSpec {
    spec.no_auth(true)
}

// ---------------------------------------------------------------------------
// Root commands: quota, whois
// ---------------------------------------------------------------------------

fn quota_command() -> RuntimeCommandSpec {
    RuntimeCommandSpec::new(
        no_auth(CommandSpec::new("quota", "Show account quota").with_system("dnshe-api")),
        async |_credential, _args| {
            let value = api("quota", None, vec![], reqwest::Method::GET, None, true, vec![]).await?;
            Ok(CommandResult::new(value))
        },
    )
}

fn whois_command() -> RuntimeCommandSpec {
    RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("whois", "Look up domain WHOIS information")
                .with_system("dnshe-api")
                .with_arg(str_flag("domain").required(true)),
        ),
        async |_credential, args| {
            let domain = required(&args, "domain")?;
            let value = api(
                "whois",
                None,
                vec![("domain", Some(domain))],
                reqwest::Method::GET,
                None,
                false,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    )
}

// ---------------------------------------------------------------------------
// Auth module
// ---------------------------------------------------------------------------

fn auth_module() -> Module {
    let login = RuntimeCommandSpec::new(
        no_auth(CommandSpec::new("login", "Login and save DNSHE API credentials")),
        async |_credential, _args| {
            let api_key = match credential("DNSHE_API_KEY", "apiKey") {
                Some(value) => value,
                None => prompt("DNSHE API Key: ")?,
            };
            let api_secret = match credential("DNSHE_API_SECRET", "apiSecret") {
                Some(value) => value,
                None => prompt("DNSHE API Secret: ")?,
            };
            let ddns_token = match credential("DNSHE_DDNS_TOKEN", "ddnsToken") {
                Some(value) => value,
                None => prompt("DNSHE DDNS Token (optional): ")?,
            };

            if api_key.is_empty() || api_secret.is_empty() {
                return Err(CliCoreError::Message(
                    "API key and secret are required.".to_owned(),
                ));
            }

            let mut data = Map::new();
            data.insert("apiKey".to_owned(), json!(api_key));
            data.insert("apiSecret".to_owned(), json!(api_secret));
            data.insert("ddnsToken".to_owned(), json!(ddns_token));
            save_config(&data)?;

            Ok(CommandResult::new(json!({ "status": "DNSHE credentials saved." })))
        },
    );

    let status = RuntimeCommandSpec::new(
        no_auth(CommandSpec::new("status", "Show local authentication status")),
        async |_credential, _args| {
            let state = |env_name: &str, key: &str| {
                if credential(env_name, key).is_some() {
                    "Configured"
                } else {
                    "Missing"
                }
            };
            Ok(CommandResult::new(json!({
                "api_key": state("DNSHE_API_KEY", "apiKey"),
                "api_secret": state("DNSHE_API_SECRET", "apiSecret"),
                "ddns_token": state("DNSHE_DDNS_TOKEN", "ddnsToken"),
            })))
        },
    );

    let logout = RuntimeCommandSpec::new(
        no_auth(CommandSpec::new("logout", "Remove saved credentials")),
        async |_credential, _args| {
            let _ = std::fs::remove_file(config_file());
            Ok(CommandResult::new(
                json!({ "status": "Logged out. Saved credentials removed." }),
            ))
        },
    );

    Module::new("Authentication", move |_context| {
        RuntimeGroupSpec::new(GroupSpec::new("auth", "Authentication"))
            .with_command(login.clone())
            .with_command(status.clone())
            .with_command(logout.clone())
    })
}

// ---------------------------------------------------------------------------
// Domains module
// ---------------------------------------------------------------------------

fn domains_module() -> Module {
    let list = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("list", "List subdomains")
                .with_arg(str_flag("search"))
                .with_arg(str_flag("rootdomain"))
                .with_arg(str_flag("status"))
                .with_arg(str_flag("sort-by"))
                .with_arg(str_flag("sort-dir"))
                .with_arg(str_flag("per-page"))
                .with_arg(str_flag("cursor-id"))
                .with_arg(str_flag("fields")),
        ),
        async |_credential, args| {
            let value = api(
                "subdomains",
                Some("list"),
                vec![
                    ("search", arg(&args, "search")),
                    ("rootdomain", arg(&args, "rootdomain")),
                    ("status", arg(&args, "status")),
                    ("sort_by", arg(&args, "sort-by")),
                    ("sort_dir", arg(&args, "sort-dir")),
                    ("per_page", arg(&args, "per-page")),
                    ("cursor_id", arg(&args, "cursor-id")),
                    ("fields", arg(&args, "fields")),
                ],
                reqwest::Method::GET,
                None,
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let create = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("create", "Register a subdomain")
                .with_arg(str_flag("subdomain"))
                .with_arg(str_flag("domain")),
        ),
        async |_credential, args| {
            let subdomain = match arg(&args, "subdomain") {
                Some(value) => value,
                None => prompt("Subdomain: ")?,
            };
            let domain = match arg(&args, "domain") {
                Some(value) => value,
                None => prompt("Root domain: ")?,
            };
            let value = api(
                "subdomains",
                Some("create"),
                vec![],
                reqwest::Method::POST,
                Some(json!({ "subdomain": subdomain, "domain": domain })),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let get = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("get", "Get subdomain details and DNS records")
                .with_arg(str_flag("id").required(true)),
        ),
        async |_credential, args| {
            let id = required(&args, "id")?;
            let value = api(
                "subdomains",
                Some("get"),
                vec![("subdomain_id", Some(id))],
                reqwest::Method::GET,
                None,
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let renew = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("renew", "Renew a subdomain")
                .with_arg(str_flag("id").required(true)),
        ),
        async |_credential, args| {
            let id = required(&args, "id")?;
            let value = api(
                "subdomains",
                Some("renew"),
                vec![],
                reqwest::Method::POST,
                Some(json!({ "subdomain_id": id })),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let delete = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("delete", "Delete a subdomain")
                .with_arg(str_flag("id").required(true))
                .with_arg(bool_flag("yes", "Skip confirmation")),
        ),
        async |_credential, args| {
            let id = required(&args, "id")?;
            if !flag(&args, "yes") {
                let answer = prompt(&format!("Delete subdomain {id}? (yes/no): "))?;
                if !answer.eq_ignore_ascii_case("yes") {
                    return Ok(CommandResult::new(json!({ "cancelled": true })));
                }
            }
            let value = api(
                "subdomains",
                Some("delete"),
                vec![],
                reqwest::Method::POST,
                Some(json!({ "subdomain_id": id })),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    Module::new("Domains", move |_context| {
        RuntimeGroupSpec::new(GroupSpec::new("domains", "Manage subdomains"))
            .with_command(list.clone())
            .with_command(create.clone())
            .with_command(get.clone())
            .with_command(renew.clone())
            .with_command(delete.clone())
    })
}

// ---------------------------------------------------------------------------
// DNS records module
// ---------------------------------------------------------------------------

fn dns_module() -> Module {
    let list = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("list", "List DNS records")
                .with_arg(str_flag("id").required(true)),
        ),
        async |_credential, args| {
            let id = required(&args, "id")?;
            let value = api(
                "dns_records",
                Some("list"),
                vec![("subdomain_id", Some(id))],
                reqwest::Method::GET,
                None,
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let create = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("create", "Create DNS record")
                .with_arg(str_flag("data").help("JSON request body")),
        ),
        async |_credential, args| {
            let body = match parse_data(arg(&args, "data"))? {
                Some(value) => value,
                None => json!({
                    "subdomain_id": prompt("Subdomain ID: ")?,
                    "type": prompt("Record type (A/AAAA/CNAME/MX/TXT/NS/SRV/CAA): ")?,
                    "name": prompt("Record name (@ for root): ")?,
                    "content": prompt("Record content: ")?,
                }),
            };
            let value = api(
                "dns_records",
                Some("create"),
                vec![],
                reqwest::Method::POST,
                Some(body),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let update = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("update", "Modify DNS record")
                .with_arg(str_flag("data").help("JSON request body")),
        ),
        async |_credential, args| {
            let body = match parse_data(arg(&args, "data"))? {
                Some(value) => value,
                None => {
                    let ttl_input = prompt("TTL: ")?;
                    let ttl: u64 = if ttl_input.is_empty() {
                        600
                    } else {
                        ttl_input.parse().map_err(|_| {
                            CliCoreError::Message("TTL must be a number".to_owned())
                        })?
                    };
                    json!({
                        "id": prompt("Record ID: ")?,
                        "type": prompt("Record type: ")?,
                        "content": prompt("Record content: ")?,
                        "ttl": ttl,
                    })
                }
            };
            let value = api(
                "dns_records",
                Some("modify"),
                vec![],
                reqwest::Method::POST,
                Some(body),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let delete = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("delete", "Delete DNS record by ID or provider record ID")
                .with_arg(str_flag("id"))
                .with_arg(str_flag("record-id"))
                .with_arg(bool_flag("yes", "Skip confirmation")),
        ),
        async |_credential, args| {
            let body = if let Some(id) = arg(&args, "id") {
                json!({ "id": id })
            } else if let Some(record_id) = arg(&args, "record-id") {
                json!({ "record_id": record_id })
            } else {
                return Err(CliCoreError::Message(
                    "Provide --id or --record-id".to_owned(),
                ));
            };

            if !flag(&args, "yes") {
                let answer = prompt("Delete this DNS record? (yes/no): ")?;
                if !answer.eq_ignore_ascii_case("yes") {
                    return Ok(CommandResult::new(json!({ "cancelled": true })));
                }
            }

            let value = api(
                "dns_records",
                Some("delete"),
                vec![],
                reqwest::Method::POST,
                Some(body),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    Module::new("DNS Records", move |_context| {
        RuntimeGroupSpec::new(GroupSpec::new("dns", "Manage DNS records"))
            .with_command(list.clone())
            .with_command(create.clone())
            .with_command(update.clone())
            .with_command(delete.clone())
    })
}

// ---------------------------------------------------------------------------
// DDNS module
// ---------------------------------------------------------------------------

fn ddns_module() -> Module {
    let update = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("update", "Update dynamic IP").with_arg(str_flag("ip")),
        ),
        async |_credential, args| {
            let token = match credential("DNSHE_DDNS_TOKEN", "ddnsToken") {
                Some(token) => token,
                None => {
                    return Err(CliCoreError::Message(
                        "Missing DNSHE DDNS token.".to_owned(),
                    ));
                }
            };

            let ip = arg(&args, "ip");
            let headers = match &ip {
                Some(_) => vec![("X-DDNS-Token", token)],
                None => vec![("Authorization", format!("Bearer {token}"))],
            };
            let body = ip.map(|ip| json!({ "ip": ip }));

            let value = api(
                "ddns",
                Some("update"),
                vec![],
                reqwest::Method::POST,
                body,
                false,
                headers,
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    Module::new("Dynamic DNS", move |_context| {
        RuntimeGroupSpec::new(GroupSpec::new("ddns", "Dynamic DNS"))
            .with_command(update.clone())
    })
}

// ---------------------------------------------------------------------------
// API keys module
// ---------------------------------------------------------------------------

fn keys_module() -> Module {
    let list = RuntimeCommandSpec::new(
        no_auth(CommandSpec::new("list", "List API keys")),
        async |_credential, _args| {
            let value = api("keys", Some("list"), vec![], reqwest::Method::GET, None, true, vec![]).await?;
            Ok(CommandResult::new(value))
        },
    );

    let create = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("create", "Create an API key")
                .with_arg(str_flag("name"))
                .with_arg(str_flag("whitelist")),
        ),
        async |_credential, args| {
            let name = match arg(&args, "name") {
                Some(value) => value,
                None => prompt("Key name: ")?,
            };
            let whitelist = arg(&args, "whitelist").unwrap_or_default();
            let value = api(
                "keys",
                Some("create"),
                vec![],
                reqwest::Method::POST,
                Some(json!({ "key_name": name, "ip_whitelist": whitelist })),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let regenerate = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("regenerate", "Regenerate an API key")
                .with_arg(str_flag("id").required(true)),
        ),
        async |_credential, args| {
            let id = required(&args, "id")?;
            let value = api(
                "keys",
                Some("regenerate"),
                vec![],
                reqwest::Method::POST,
                Some(json!({ "key_id": id })),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let delete = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("delete", "Delete an API key")
                .with_arg(str_flag("id").required(true))
                .with_arg(bool_flag("yes", "Skip confirmation")),
        ),
        async |_credential, args| {
            let id = required(&args, "id")?;
            if !flag(&args, "yes") {
                let answer = prompt("Delete API key? (yes/no): ")?;
                if !answer.eq_ignore_ascii_case("yes") {
                    return Ok(CommandResult::new(json!({ "cancelled": true })));
                }
            }
            let value = api(
                "keys",
                Some("delete"),
                vec![],
                reqwest::Method::POST,
                Some(json!({ "key_id": id })),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    Module::new("API Keys", move |_context| {
        RuntimeGroupSpec::new(GroupSpec::new("keys", "Manage API keys"))
            .with_command(list.clone())
            .with_command(create.clone())
            .with_command(regenerate.clone())
            .with_command(delete.clone())
    })
}

// ---------------------------------------------------------------------------
// Domain gifts module
// ---------------------------------------------------------------------------

fn gifts_module() -> Module {
    let list = RuntimeCommandSpec::new(
        no_auth(CommandSpec::new("list", "List domain gifts")),
        async |_credential, _args| {
            let value = api("gifts", Some("list"), vec![], reqwest::Method::GET, None, true, vec![]).await?;
            Ok(CommandResult::new(value))
        },
    );

    let initiate = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("initiate", "Initiate a domain gift")
                .with_arg(str_flag("id").required(true)),
        ),
        async |_credential, args| {
            let id = required(&args, "id")?;
            let value = api(
                "gifts",
                Some("initiate"),
                vec![],
                reqwest::Method::POST,
                Some(json!({ "subdomain_id": id })),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let accept = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("accept", "Accept a domain gift").with_arg(str_flag("code")),
        ),
        async |_credential, args| {
            let code = match arg(&args, "code") {
                Some(value) => value,
                None => prompt("Gift code: ")?,
            };
            let value = api(
                "gifts",
                Some("accept"),
                vec![],
                reqwest::Method::POST,
                Some(json!({ "code": code })),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    let cancel = RuntimeCommandSpec::new(
        no_auth(
            CommandSpec::new("cancel", "Cancel a domain gift")
                .with_arg(str_flag("id").required(true)),
        ),
        async |_credential, args| {
            let id = required(&args, "id")?;
            let value = api(
                "gifts",
                Some("cancel"),
                vec![],
                reqwest::Method::POST,
                Some(json!({ "gift_id": id })),
                true,
                vec![],
            )
            .await?;
            Ok(CommandResult::new(value))
        },
    );

    Module::new("Domain Gifts", move |_context| {
        RuntimeGroupSpec::new(GroupSpec::new("domain-gifts", "Domain gifts"))
            .with_command(list.clone())
            .with_command(initiate.clone())
            .with_command(accept.clone())
            .with_command(cancel.clone())
    })
}

// ---------------------------------------------------------------------------
// Entrypoint
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() -> ExitCode {
    let config = CliConfig::new("dnshe-tool", "DNSHE Domain Hub API CLI", "dnshe-tool")
        .with_build(BuildInfo::new(VERSION))
        // Root commands
        .with_command(quota_command())
        .with_command(whois_command())
        // Modules
        .with_module(auth_module())
        .with_module(domains_module())
        .with_module(dns_module())
        .with_module(ddns_module())
        .with_module(keys_module())
        .with_module(gifts_module());

    let cli = Cli::new(config);
    cli.execute().await
}
