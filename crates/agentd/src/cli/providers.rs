//! `agentd providers` and `agentd secrets`: how a server's agents reach a
//! model vendor.
//!
//! Decision: a secret's value comes from standard input or from a named
//! environment variable, never from an argument, which other users of the
//! machine can read and a shell writes to its history.

use std::io::{IsTerminal, Read};

use anyhow::Result;
use clap::Subcommand;
use everruns_cli_contract::ui;
use reqwest::Method;
use serde_json::{Map, Value, json};

use super::client::{Client, Connection, segment, session_id};
use super::output::{Failure, Output, table};

#[derive(Subcommand)]
pub(super) enum Providers {
    /// Check a provider and optionally a model against the vendor catalog without sending a prompt
    Check {
        /// Provider name, optionally followed by /MODEL
        #[arg(value_name = "PROVIDER[/MODEL]")]
        target: String,
    },
    /// List the providers agents can use
    List,
    /// Show a provider's settings and the name of its secret
    Show {
        /// Provider name
        provider: String,
    },
    /// Create a provider, or replace all its settings
    #[command(
        after_help = "Examples:\n  agentd providers set openai --secret openai-key\n  agentd providers set local --driver openai --secret local-key --base-url http://localhost:8000/v1"
    )]
    Set {
        /// Name that agents use, before the slash in `openai/gpt-6-luna`
        provider: String,
        /// How to talk to the vendor, from `agentd providers drivers`.
        /// Default: the driver with the provider's name
        #[arg(long)]
        driver: Option<String>,
        /// The secret that holds its key, from `agentd secrets set`
        #[arg(long, value_name = "NAME")]
        secret: Option<String>,
        /// The vendor's address, when it is not the driver's usual one
        #[arg(long, value_name = "URL")]
        base_url: Option<String>,
        /// The chat API, for drivers that have several
        #[arg(long)]
        api: Option<String>,
    },
    /// Delete a provider. Its secret stays
    Delete {
        /// Provider name
        provider: String,
    },
    /// Ask the vendor which models a provider's key can use
    Models {
        /// Provider name
        provider: String,
        /// Ask again now. An answer is otherwise kept for 10 minutes
        #[arg(long)]
        refresh: bool,
    },
    /// List the drivers and what a secret for each holds
    Drivers,
    /// Give one agent or session its own key for a provider
    ///
    /// Only the key changes. The driver and address stay the provider's.
    #[command(
        after_help = "Example:\n  agentd providers set-key openai --secret orders-key --agent orders"
    )]
    SetKey {
        /// Provider name
        provider: String,
        /// The secret that holds the key
        #[arg(long, value_name = "NAME")]
        secret: String,
        #[command(flatten)]
        holder: Holder,
    },
    /// Go back to the provider's own key for an agent or session
    UnsetKey {
        /// Provider name
        provider: String,
        #[command(flatten)]
        holder: Holder,
    },
}

#[derive(Subcommand)]
pub(super) enum Secrets {
    /// List secrets by name, and what uses each. Never their values
    List,
    /// Store a secret, or replace its value
    ///
    /// Reads the value from standard input, or from the environment with
    /// --from-env. It cannot be an argument, because other programs can see
    /// those.
    Set {
        /// Secret name
        name: String,
        /// Environment variable that holds the value. For a secret with
        /// several values, repeat it as FIELD=VARIABLE
        #[arg(long, value_name = "VARIABLE")]
        from_env: Vec<String>,
        #[command(flatten)]
        holder: Holder,
    },
    /// Delete a secret. Refused while a provider uses it
    Delete {
        /// Secret name
        name: String,
        #[command(flatten)]
        holder: Holder,
    },
}

/// Whose it is, when it is not the whole namespace's.
#[derive(clap::Args)]
pub(super) struct Holder {
    /// Only for this agent's sessions
    #[arg(long, value_name = "AGENT")]
    pub agent: Option<String>,
    /// Only for this session
    #[arg(long, value_name = "SESSION", conflicts_with = "agent")]
    pub session: Option<String>,
}

/// Say what was done, in both kinds of output.
fn done(output: Output, id: &str, outcome: &str) {
    if output.is_text() {
        println!("{outcome:<10} {id}");
    } else {
        output.print(&json!({ "id": id, "outcome": outcome }));
    }
}

fn cell(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

// A model ID can itself contain slashes, for example on OpenRouter.
fn check_target(target: &str) -> Result<(&str, Option<&str>)> {
    let pair = target
        .split_once('/')
        .map_or((target, None), |(p, m)| (p, Some(m)));
    if pair.0.is_empty() || pair.1 == Some("") {
        return Err(Failure::new("invalid_request", "Use PROVIDER or PROVIDER/MODEL").into());
    }
    Ok(pair)
}

fn catalog_ids(catalog: &Value) -> Result<Vec<&str>> {
    if catalog["supported"] != true {
        return Err(Failure::new(
            "catalog_unavailable",
            "This driver cannot check model access by listing models",
        )
        .hint(
            "Check the provider settings and use a short prompt only if you accept vendor charges",
        )
        .into());
    }
    Ok(rows(catalog).filter_map(|m| m["id"].as_str()).collect())
}

/// The path everything of a namespace is under. The default one's short path
/// also works on servers older than namespaces in commands.
fn root(namespace: Option<&str>) -> Result<String> {
    Ok(match namespace {
        Some(name) => format!("/v1/namespaces/{}", segment(name)?),
        None => "/v1".into(),
    })
}

/// The path of what `holder` names: an agent, a session or the namespace.
fn held(namespace: Option<&str>, holder: &Holder) -> Result<String> {
    match (&holder.agent, &holder.session) {
        (_, Some(_)) if namespace.is_some() => Err(Failure::new(
            "invalid_request",
            "--namespace does not go with --session: a session has one already",
        )
        .into()),
        (_, Some(session)) => Ok(format!("/v1/sessions/{}", session_id(session)?)),
        (Some(agent), None) => Ok(format!("{}/agents/{}", root(namespace)?, segment(agent)?)),
        (None, None) => root(namespace),
    }
}

/// The path of a key override. It must name its holder: without one the same
/// path is the provider itself, and unsetting its key would delete it.
fn own_key(namespace: Option<&str>, holder: &Holder, provider: &str) -> Result<String> {
    if holder.agent.is_none() && holder.session.is_none() {
        return Err(
            Failure::new("invalid_request", "whose key? Name an agent or a session")
                .hint("Add --agent AGENT or --session SESSION. `agentd providers set` changes the provider for everyone")
                .into(),
        );
    }
    Ok(format!(
        "{}/providers/{}",
        held(namespace, holder)?,
        segment(provider)?
    ))
}

/// A 404 about `name`, in the words of the command that got it.
fn missing(error: anyhow::Error, what: &str, name: &str, list: &str) -> anyhow::Error {
    let mut failure = Failure::of(&error);
    if failure.status == Some(404) {
        failure.message = format!("no {what} {name} in this namespace");
        failure.hint = Some(format!("See `{list}`"));
    }
    failure.into()
}

fn rows(listed: &Value) -> impl Iterator<Item = &Value> {
    listed["data"].as_array().into_iter().flatten()
}

pub async fn providers(
    command: Providers,
    namespace: Option<&str>,
    connection: &Connection,
    output: Output,
) -> Result<()> {
    let client = Client::new(connection)?;
    let base = format!("{}/providers", root(namespace)?);
    let no_provider = |error, name: &str| missing(error, "provider", name, "agentd providers list");
    match command {
        Providers::Check { target } => {
            let (provider, model) = check_target(&target)?;
            let path = format!("{base}/{}", segment(provider)?);
            let catalog = client
                .get(&format!("{path}/models?refresh=true"))
                .await
                .map_err(|err| no_provider(err, provider))?;
            let ids = catalog_ids(&catalog)?;
            if let Some(model) = model
                && !ids.contains(&model)
            {
                let reason = format!("{provider} did not list {model}");
                let hint =
                    format!("Run `agentd providers models {provider}` and check account access");
                return Err(Failure::new("model_not_listed", reason).hint(hint).into());
            }
            if output.is_text() {
                println!("{target}  catalog OK ({} models)", ids.len());
            } else {
                output.print(&json!({"provider":provider,"model":model,"models":ids.len()}));
            }
        }
        Providers::List => {
            let listed = client.get(&base).await?;
            if !output.is_text() {
                output.print(&listed);
                return Ok(());
            }
            let rows: Vec<_> = rows(&listed)
                .map(|provider| {
                    ["name", "driver", "secret", "base_url"]
                        .map(|field| cell(&provider[field]))
                        .to_vec()
                })
                .collect();
            if rows.is_empty() {
                ui::note("No providers yet. Create one with `agentd providers set`");
            } else {
                table(&["NAME", "DRIVER", "SECRET", "BASE URL"], &rows);
            }
        }
        Providers::Show { provider } => {
            let found = client
                .get(&format!("{base}/{}", segment(&provider)?))
                .await
                .map_err(|error| no_provider(error, &provider))?;
            if output.is_text() {
                println!("{}", Output::Yaml.render(&found));
            } else {
                output.print(&found);
            }
        }
        Providers::Set {
            provider,
            driver,
            secret,
            base_url,
            api,
        } => {
            let mut body = json!({ "driver": driver.as_deref().unwrap_or(&provider) });
            for (field, value) in [("secret", secret), ("base_url", base_url), ("api", api)] {
                if let Some(value) = value {
                    body[field] = json!(value);
                }
            }
            let path = format!("{base}/{}", segment(&provider)?);
            let saved = client
                .call(Method::PUT, &path, Some(&body))
                .await
                .map_err(|error| {
                    let mut failure = Failure::of(&error);
                    if failure.message.starts_with("no driver") {
                        failure.message = format!("no driver {}", body["driver"]);
                        failure.hint =
                            Some("Name one from `agentd providers drivers` with --driver".into());
                    }
                    failure
                })?;
            if output.is_text() {
                done(output, &cell(&saved["name"]), "saved");
                ui::detail(format!(
                    "Check it with `agentd providers models {provider}`"
                ));
            } else {
                output.print(&saved);
            }
        }
        Providers::Delete { provider } => {
            let path = format!("{base}/{}", segment(&provider)?);
            // The API deletes what is not there without a word. A person who
            // mistyped the name wants to know.
            client
                .get(&path)
                .await
                .map_err(|error| no_provider(error, &provider))?;
            client.call(Method::DELETE, &path, None).await?;
            done(output, &provider, "deleted");
        }
        Providers::Models { provider, refresh } => {
            let query = if refresh { "?refresh=true" } else { "" };
            let listed = client
                .get(&format!("{base}/{}/models{query}", segment(&provider)?))
                .await
                .map_err(|error| no_provider(error, &provider))?;
            if !output.is_text() {
                output.print(&listed);
                return Ok(());
            }
            if listed["supported"] == false {
                ui::note(format!(
                    "{provider} has no list of models that agentd can read. See the vendor's documentation"
                ));
                return Ok(());
            }
            let rows: Vec<_> = rows(&listed)
                .map(|model| ["id", "name", "context_window"].map(|field| cell(&model[field])))
                .map(|row| row.to_vec())
                .collect();
            if rows.is_empty() {
                ui::note(format!("{provider} lists no models"));
            } else {
                table(&["ID", "NAME", "CONTEXT"], &rows);
            }
        }
        Providers::Drivers => {
            let listed = client.get("/v1/drivers").await?;
            if !output.is_text() {
                output.print(&listed);
                return Ok(());
            }
            let rows: Vec<_> = rows(&listed)
                .map(|driver| {
                    let apis: Vec<_> = driver["apis"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(cell)
                        .collect();
                    vec![cell(&driver["id"]), secret_fields(driver), apis.join(", ")]
                })
                .collect();
            table(&["DRIVER", "SECRET", "APIS"], &rows);
        }
        Providers::SetKey {
            provider,
            secret,
            holder,
        } => {
            let path = own_key(namespace, &holder, &provider)?;
            let saved = client
                .call(Method::PUT, &path, Some(&json!({ "secret": secret })))
                .await?;
            if output.is_text() {
                done(output, &provider, "key set");
            } else {
                output.print(&saved);
            }
        }
        Providers::UnsetKey { provider, holder } => {
            let path = own_key(namespace, &holder, &provider)?;
            client.call(Method::DELETE, &path, None).await?;
            done(output, &provider, "key unset");
        }
    }
    Ok(())
}

/// What a secret for `driver` holds: alternatives, each a set of fields, with
/// the optional ones in brackets.
fn secret_fields(driver: &Value) -> String {
    let alternatives: Vec<_> = driver["credentials"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|schema| {
            let fields = schema["fields"].as_array().into_iter().flatten();
            fields
                .map(|field| match field["required"].as_bool() {
                    Some(false) => format!("[{}]", cell(&field["name"])),
                    _ => cell(&field["name"]),
                })
                .collect::<Vec<_>>()
                .join(" + ")
        })
        .collect();
    if alternatives.is_empty() {
        return "none".into();
    }
    alternatives.join(" or ")
}

pub async fn secrets(
    command: Secrets,
    namespace: Option<&str>,
    connection: &Connection,
    output: Output,
) -> Result<()> {
    let client = Client::new(connection)?;
    let list = format!("{}/secrets", root(namespace)?);
    match command {
        Secrets::List => {
            let listed = client.get(&list).await?;
            if !output.is_text() {
                output.print(&listed);
                return Ok(());
            }
            let rows: Vec<_> = rows(&listed)
                .map(|secret| {
                    let id = cell(&secret["name"]);
                    let (name, scope) = id.split_once('@').unwrap_or((&id, ""));
                    let users: Vec<_> = secret["bound"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|id| user(&cell(id)))
                        .collect();
                    vec![
                        name.to_owned(),
                        scope.replacen('.', " ", 1),
                        cell(&secret["revision"]),
                        users.join(", "),
                    ]
                })
                .collect();
            if rows.is_empty() {
                ui::note("No secrets yet. Store one with `agentd secrets set`");
            } else {
                table(&["NAME", "ONLY FOR", "REVISION", "USED BY"], &rows);
            }
        }
        Secrets::Set {
            name,
            from_env,
            holder,
        } => {
            let path = format!("{}/secrets/{}", held(namespace, &holder)?, segment(&name)?);
            let value = value(&from_env, |variable| std::env::var(variable).ok())?;
            client
                .call(Method::PUT, &path, Some(&json!({ "value": value })))
                .await?;
            done(output, &name, "saved");
        }
        Secrets::Delete { name, holder } => {
            let path = format!("{}/secrets/{}", held(namespace, &holder)?, segment(&name)?);
            // As with providers. A session may be in another namespace, so
            // there this list does not tell.
            if holder.session.is_none() {
                let id = match &holder.agent {
                    Some(agent) => format!("{name}@agent.{agent}"),
                    None => name.clone(),
                };
                let listed = client.get(&list).await?;
                if !rows(&listed).any(|secret| secret["name"] == id.as_str()) {
                    return Err(Failure::new("not_found", format!("no secret {name}"))
                        .hint("See `agentd secrets list`")
                        .into());
                }
            }
            client.call(Method::DELETE, &path, None).await?;
            done(output, &name, "deleted");
        }
    }
    Ok(())
}

/// A connection id of the API in words: `llm-key:openai@agent.orders` is
/// provider openai for agent orders.
fn user(id: &str) -> String {
    let (id, scope) = id.split_once('@').unwrap_or((id, ""));
    let name = match id.split_once(':') {
        Some(("llm" | "llm-key", provider)) => format!("provider {provider}"),
        _ => id.to_owned(),
    };
    match scope.split_once('.') {
        Some((kind, holder)) => format!("{name} for {kind} {holder}"),
        None => name,
    }
}

/// The secret's value: one variable's, an object of `FIELD=VARIABLE`s, or
/// what standard input holds.
fn value(from_env: &[String], read: impl Fn(&str) -> Option<String>) -> Result<Value> {
    let variable = |name: &str| {
        read(name).filter(|value| !value.is_empty()).ok_or_else(|| {
            Failure::new("no_value", format!("the variable {name} is not set"))
                .hint("--from-env takes a variable's name, not the secret itself")
        })
    };
    if let [name] = from_env
        && !name.contains('=')
    {
        return Ok(json!(variable(name)?));
    }
    if !from_env.is_empty() {
        let mut fields = Map::new();
        for pair in from_env {
            let (field, name) = pair
                .split_once('=')
                .filter(|(field, name)| !field.is_empty() && !name.is_empty())
                .ok_or_else(|| {
                    Failure::new(
                        "invalid_value",
                        "with several values each --from-env is FIELD=VARIABLE",
                    )
                    .hint("See each driver's fields with `agentd providers drivers`")
                })?;
            if fields.contains_key(field) {
                return Err(
                    Failure::new("invalid_value", format!("{field} is given twice")).into(),
                );
            }
            fields.insert(field.to_owned(), json!(variable(name)?));
        }
        return Ok(Value::Object(fields));
    }
    let no_value = |message: &str| {
        Failure::new("no_value", message).hint(
            "Name a variable that holds it with --from-env, or pipe it in: `agentd secrets set NAME < FILE`",
        )
    };
    if std::io::stdin().is_terminal() {
        return Err(no_value("no value given").into());
    }
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text)?;
    // `echo` and editors end a line; no vendor's key does.
    let text = text
        .strip_suffix('\n')
        .map(|text| text.strip_suffix('\r').unwrap_or(text))
        .unwrap_or(&text);
    if text.is_empty() {
        return Err(no_value("standard input is empty").into());
    }
    Ok(json!(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(name: &str) -> Option<String> {
        match name {
            "ID" => Some("client".into()),
            "KEY" => Some("sk-1".into()),
            "EMPTY" => Some(String::new()),
            _ => None,
        }
    }

    fn given(pairs: &[&str]) -> Result<Value> {
        let pairs: Vec<_> = pairs.iter().map(ToString::to_string).collect();
        value(&pairs, read)
    }

    #[test]
    fn a_secret_is_one_variable_or_an_object_of_them() {
        assert_eq!(given(&["KEY"]).unwrap(), json!("sk-1"));
        assert_eq!(
            given(&["client_id=ID", "client_secret=KEY"]).unwrap(),
            json!({ "client_id": "client", "client_secret": "sk-1" })
        );
        for wrong in [
            &["EMPTY"][..],
            &["NONE"],
            &["KEY", "ID"],
            &["a=KEY", "a=ID"],
            &["a="],
        ] {
            assert!(given(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn users_and_fields_read_as_words() {
        assert_eq!(user("llm:openai"), "provider openai");
        assert_eq!(
            user("llm-key:openai@agent.orders"),
            "provider openai for agent orders"
        );
        assert_eq!(user("github"), "github");
        let driver = json!({ "credentials": [
            { "name": "key", "fields": [{ "name": "api_key", "required": true }] },
            { "name": "app", "fields": [
                { "name": "client_id", "required": true },
                { "name": "scope", "required": false },
            ] },
        ] });
        assert_eq!(secret_fields(&driver), "api_key or client_id + [scope]");
        assert_eq!(secret_fields(&json!({ "credentials": [] })), "none");
    }

    #[test]
    fn a_path_names_the_narrowest_holder() {
        let agent = Holder {
            agent: Some("orders".into()),
            session: None,
        };
        let nobody = Holder {
            agent: None,
            session: None,
        };
        assert_eq!(held(None, &nobody).unwrap(), "/v1");
        assert_eq!(held(None, &agent).unwrap(), "/v1/agents/orders");
        assert_eq!(
            held(Some("shop"), &agent).unwrap(),
            "/v1/namespaces/shop/agents/orders"
        );
        assert_eq!(
            own_key(None, &agent, "openai").unwrap(),
            "/v1/agents/orders/providers/openai"
        );
        assert!(own_key(None, &nobody, "openai").is_err());
    }

    #[test]
    fn catalog_check_preserves_vendor_model_paths() {
        assert_eq!(
            super::check_target("router/meta/model").unwrap(),
            ("router", Some("meta/model"))
        );
        assert!(super::check_target("router/").is_err());
        assert!(super::catalog_ids(&serde_json::json!({"supported":false})).is_err());
        let catalog = serde_json::json!({"supported":true, "data":[{"id":"meta/model"}]});
        assert_eq!(super::catalog_ids(&catalog).unwrap(), vec!["meta/model"]);
    }
}
