//! `agentd k8s`: run agentd on its own in a Kubernetes cluster with the
//! `agentd` Helm chart (`charts/agentd`), the way `everruns k8s` runs the
//! whole Platform.
//!
//! Decisions:
//! - `up` describes an end state (a healthy install the caller can reach with
//!   a key) and is the repair path when run again. It never moves the chart
//!   to another version unless asked (`--chart-version`).
//! - The cluster is the record, so nothing is written on this machine. Helm
//!   keeps the values the chart was installed with (`helm get values`); later
//!   runs start from them, so a flag given once stays. The API key, the data
//!   plane key and copied provider keys live in Secrets `up` makes, which
//!   `uninstall` keeps and `destroy` deletes.
//! - The data plane key gets its own Secret only on a first install. An
//!   install that already keeps `dp.key` in its volume keeps doing so:
//!   switching keys would make every secret sealed with the old one
//!   unreadable.
//! - Two shapes, chosen at the first install: one pod running `agentd
//!   serve` (the default), or `--ha`, the chart's split roles (a Raft shard,
//!   executors, gateways) over a shared object store. They keep their data
//!   differently, so `up` refuses to switch an existing install.
//! - Shell out to `kubectl` and `helm`, which already know the kubeconfig and
//!   its cloud sign-in plugins (as `everruns k8s` does). `AGENTD_KUBECTL` and
//!   `AGENTD_HELM` name other binaries.
//! - A subcommand of the `agentd` binary, not a crate or a command of the
//!   `everruns` CLI: whoever runs agentd on its own has this binary and
//!   nothing else.
//! - It looks and asks like `everruns k8s up`: the same banner, sections,
//!   marks, spinner and closing box from the CLI contract's terminal UI. A
//!   first install asks for the context when there are several, confirms the
//!   target, then asks what the flags leave open; `--yes` asks nothing.

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use clap::{Args, Subcommand};
use serde_json::{Value, json};

// The `everruns` CLI's terminal look, shared rather than copied.
use everruns_cli_contract::ui;

const CHART_OCI: &str = "oci://ghcr.io/everruns/charts/agentd";
const API_PORT: u16 = 7700;

#[derive(Subcommand)]
pub enum K8sCommand {
    /// Install agentd into the current Kubernetes cluster, or repair it. Safe to run again
    Up(Box<UpArgs>),
    /// Show where the install is, its pod and whether it answers
    Status(Target),
    /// Print the API key's secret, for `export AGENTD_API_KEY=$(agentd k8s key)`
    Key(Target),
    /// Forward a local port to the install's API (http://127.0.0.1:7700)
    PortForward {
        #[command(flatten)]
        target: Target,
        /// Local port
        #[arg(long, default_value_t = API_PORT)]
        port: u16,
    },
    /// Show the pods' logs
    Logs {
        #[command(flatten)]
        target: Target,
        /// Only this part of an HA install: shard, executor or gateway
        component: Option<String>,
        /// Print what is there and exit instead of following
        #[arg(long)]
        no_follow: bool,
    },
    /// Remove the workload. The volume (sessions, history) and the keys are kept
    Uninstall(Target),
    /// Delete the install and everything it made: workload, volume, keys, and the namespace
    /// when nothing else is in it. Asks first
    Destroy {
        #[command(flatten)]
        target: Target,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
}

/// Where one install lives.
#[derive(Args, Clone, Debug)]
pub struct Target {
    /// Install name, also the Helm release name
    #[arg(long, default_value = "agentd")]
    pub name: String,
    /// Namespace, created when missing
    #[arg(long, short = 'n', default_value = "agentd")]
    pub namespace: String,
    /// Kubernetes context (default: kubectl's current context)
    #[arg(long)]
    pub context: Option<String>,
}

#[derive(Args)]
pub struct UpArgs {
    #[command(flatten)]
    pub target: Target,
    /// Do not ask before a first install
    #[arg(long, short = 'y')]
    pub yes: bool,
    /// Chart: a local path such as charts/agentd, or an OCI reference
    #[arg(long, default_value = CHART_OCI)]
    pub chart: String,
    /// Chart version (default: this binary's version for the published chart)
    #[arg(long)]
    pub chart_version: Option<String>,
    /// Image tag to run, such as v0.54.0 or latest (default: the chart's release)
    #[arg(long)]
    pub image_tag: Option<String>,
    /// Object store for history, restore points and the stream
    /// (s3://bucket/prefix); unset, the pod's volume
    #[arg(long)]
    pub store: Option<String>,
    /// The label whose value groups sessions for limits, spend and keys
    #[arg(long)]
    pub group_label: Option<String>,
    /// The install's public address (https://...): sandboxes at the
    /// provider mount session files from it. Unset: one-way pushes
    #[arg(long)]
    pub public_url: Option<String>,
    /// Turns that run at once
    #[arg(long)]
    pub slots: Option<u32>,
    /// Memory sessions may use before idle ones are unloaded, in MiB
    #[arg(long)]
    pub memory_budget_mb: Option<u32>,
    /// StorageClass for the volume (default: the cluster's)
    #[arg(long)]
    pub storage_class: Option<String>,
    /// Volume size, such as 10Gi
    #[arg(long)]
    pub storage_size: Option<String>,
    /// Copy the provider keys in this shell (OPENAI_API_KEY, ANTHROPIC_API_KEY, ...) into a
    /// Secret and let agentd use them as install keys. Handy for one person's install
    #[arg(long)]
    pub env_secrets: bool,
    /// Extra chart value (key=value), as with helm --set; kept on later runs
    #[arg(long = "set", value_name = "KEY=VALUE")]
    pub set: Vec<String>,
    /// Extra values file, as with helm --values
    #[arg(long = "values", short = 'f', value_name = "FILE")]
    pub values: Vec<PathBuf>,
    /// High availability: a three-node Raft shard, executors and gateways
    /// instead of one pod, so the install survives a lost pod or machine.
    /// Needs --store s3://... (and --store-secret for its credentials). Only
    /// on a first install: the two modes keep their data differently
    #[arg(long)]
    pub ha: bool,
    /// Executors that run turns (HA)
    #[arg(long, requires = "ha")]
    pub executors: Option<u32>,
    /// Gateways that serve the API (HA)
    #[arg(long, requires = "ha")]
    pub gateways: Option<u32>,
    /// A Secret in the namespace whose entries (AWS_ACCESS_KEY_ID,
    /// AWS_SECRET_ACCESS_KEY, AWS_REGION, AWS_ENDPOINT, ...) configure the
    /// object store
    #[arg(long)]
    pub store_secret: Option<String>,
    /// How long to wait for the pods
    #[arg(long, default_value = "5m")]
    pub timeout: String,
}

pub fn run(command: K8sCommand) -> Result<()> {
    ui::init(ui::ColorChoice::Auto);
    match command {
        K8sCommand::Up(args) => up(*args),
        K8sCommand::Status(target) => status(&Cluster::resolve(target)?),
        K8sCommand::Key(target) => {
            let cluster = Cluster::resolve(target)?;
            match cluster.api_key()? {
                Some(secret) => println!("{secret}"),
                None => bail!(
                    "no API key Secret {} in {}; run `agentd k8s up`",
                    cluster.keys_secret(),
                    cluster.namespace
                ),
            }
            Ok(())
        }
        K8sCommand::PortForward { target, port } => {
            let cluster = Cluster::resolve(target)?;
            eprintln!(
                "agentd at http://127.0.0.1:{port} (Ctrl+C stops). \
                 export AGENTD_URL=http://127.0.0.1:{port}"
            );
            let status = cluster
                .kubectl()
                .args([
                    "port-forward",
                    &format!("service/{}", cluster.fullname()),
                    &format!("{port}:{API_PORT}"),
                ])
                .status()
                .context("Failed to run kubectl")?;
            exit_ok(status, "kubectl port-forward")
        }
        K8sCommand::Logs {
            target,
            component,
            no_follow,
        } => {
            let cluster = Cluster::resolve(target)?;
            let mut selector = cluster.selector();
            if let Some(c) = component {
                selector.push_str(&format!(",app.kubernetes.io/component={c}"));
            }
            let mut cmd = cluster.kubectl();
            cmd.args([
                "logs",
                "--selector",
                &selector,
                "--prefix",
                "--all-containers",
            ]);
            cmd.args(["--max-log-requests", "32", "--tail", "200"]);
            if !no_follow {
                cmd.arg("--follow");
            }
            exit_ok(
                cmd.status().context("Failed to run kubectl")?,
                "kubectl logs",
            )
        }
        K8sCommand::Uninstall(target) => {
            let cluster = Cluster::resolve(target)?;
            if cluster.release_values()?.is_none() {
                println!("No release {} in {}", cluster.name, cluster.namespace);
                return Ok(());
            }
            run_quiet(
                cluster.helm().args(["uninstall", &cluster.name, "--wait"]),
                "helm uninstall",
            )?;
            println!(
                "Removed {}. Its volume and keys are kept: `agentd k8s up` brings it back \
                 with its sessions; `agentd k8s destroy` deletes them",
                cluster.name
            );
            Ok(())
        }
        K8sCommand::Destroy { target, yes } => destroy(&Cluster::resolve(target)?, yes),
    }
}

/// One install, with the context resolved.
struct Cluster {
    name: String,
    namespace: String,
    context: String,
}

impl Cluster {
    fn resolve(target: Target) -> Result<Self> {
        let context = match target.context {
            Some(c) => c,
            None => {
                let out = Command::new(kubectl_program())
                    .args(["config", "current-context"])
                    .output()
                    .context("Failed to run kubectl; is it installed?")?;
                if !out.status.success() {
                    bail!(
                        "kubectl has no current context: {} (pick one with --context)",
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            }
        };
        Ok(Self {
            name: target.name,
            namespace: target.namespace,
            context,
        })
    }

    fn kubectl(&self) -> Command {
        let mut cmd = Command::new(kubectl_program());
        cmd.args(["--context", &self.context, "--namespace", &self.namespace]);
        cmd
    }

    fn helm(&self) -> Command {
        let mut cmd = Command::new(helm_program());
        cmd.args([
            "--kube-context",
            &self.context,
            "--namespace",
            &self.namespace,
        ]);
        cmd
    }

    /// The chart's `agentd.fullname`.
    fn fullname(&self) -> String {
        fullname(&self.name)
    }

    /// Every pod, volume and Secret of the install.
    fn selector(&self) -> String {
        format!(
            "app.kubernetes.io/name=agentd,app.kubernetes.io/instance={}",
            self.name
        )
    }

    fn keys_secret(&self) -> String {
        format!("{}-api-keys", self.fullname())
    }

    fn dp_key_secret(&self) -> String {
        format!("{}-dp-key", self.fullname())
    }

    fn store_secret(&self) -> String {
        format!("{}-store", self.fullname())
    }

    fn provider_keys_secret(&self) -> String {
        format!("{}-provider-keys", self.fullname())
    }

    /// The values the release was installed with, or `None` when there is
    /// no release yet.
    fn release_values(&self) -> Result<Option<Value>> {
        let out = self
            .helm()
            .args(["get", "values", &self.name, "--output", "json"])
            .output()
            .context("Failed to run helm; is it installed?")?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            if err.contains("not found") {
                return Ok(None);
            }
            bail!("`helm get values` failed: {}", err.trim());
        }
        let values: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        Ok(Some(if values.is_object() {
            values
        } else {
            json!({})
        }))
    }

    /// A Secret's decoded data, or `None` when it does not exist.
    fn secret(&self, name: &str) -> Result<Option<serde_json::Map<String, Value>>> {
        let out = self
            .kubectl()
            .args([
                "get",
                "secret",
                name,
                "--output",
                "json",
                "--ignore-not-found",
            ])
            .output()
            .context("Failed to run kubectl")?;
        if !out.status.success() {
            bail!(
                "`kubectl get secret {name}` failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        if out.stdout.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        let secret: Value = serde_json::from_slice(&out.stdout)?;
        let mut data = serde_json::Map::new();
        for (k, v) in secret["data"].as_object().into_iter().flatten() {
            let raw = base64::engine::general_purpose::STANDARD
                .decode(v.as_str().unwrap_or_default())
                .with_context(|| format!("Secret {name} key {k} is not base64"))?;
            data.insert(
                k.clone(),
                Value::String(String::from_utf8_lossy(&raw).into()),
            );
        }
        Ok(Some(data))
    }

    /// The first API key's secret, from the Secret `up` made (or the one
    /// the release names).
    fn api_key(&self) -> Result<Option<String>> {
        let name = self
            .release_values()?
            .and_then(|v| v["apiKeys"]["existingSecret"].as_str().map(str::to_string))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.keys_secret());
        Ok(self
            .secret(&name)?
            .and_then(|d| {
                d.get("api-keys")
                    .and_then(Value::as_str)
                    .map(first_key_secret)
            })
            .flatten())
    }

    /// Create or replace a Secret from the manifest on stdin, so its values
    /// never show in a process list.
    fn apply_secret(&self, name: &str, data: &serde_json::Map<String, Value>) -> Result<()> {
        let manifest = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": name,
                "labels": {
                    "app.kubernetes.io/name": "agentd",
                    "app.kubernetes.io/instance": self.name,
                    "app.kubernetes.io/managed-by": "agentd-k8s",
                },
            },
            "type": "Opaque",
            "stringData": data,
        });
        let mut child = self
            .kubectl()
            .args(["apply", "--filename", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("Failed to run kubectl")?;
        child
            .stdin
            .take()
            .context("kubectl has no stdin")?
            .write_all(manifest.to_string().as_bytes())?;
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!(
                "could not write Secret {name}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }

    fn ensure_namespace(&self) -> Result<()> {
        let mut base = Command::new(kubectl_program());
        base.args(["--context", &self.context]);
        let exists = base
            .args(["get", "namespace", &self.namespace])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("Failed to run kubectl")?
            .success();
        if !exists {
            run_quiet(
                Command::new(kubectl_program()).args([
                    "--context",
                    &self.context,
                    "create",
                    "namespace",
                    &self.namespace,
                ]),
                "kubectl create namespace",
            )?;
        }
        Ok(())
    }

    /// `GET /health` through the API server's service proxy, so it works
    /// without a port-forward.
    fn health(&self, tls: bool) -> std::result::Result<String, String> {
        let scheme = if tls { "https:" } else { "" };
        let url = format!(
            "/api/v1/namespaces/{}/services/{scheme}{}:api/proxy/health",
            self.namespace,
            self.fullname()
        );
        let out = self
            .kubectl()
            .args(["get", "--raw", &url, "--request-timeout", "10s"])
            .output()
            .map_err(|e| format!("could not run kubectl: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("no answer")
                .trim()
                .to_string())
        }
    }
}

fn up(mut args: UpArgs) -> Result<()> {
    for (tool, program) in [("kubectl", kubectl_program()), ("helm", helm_program())] {
        let found = Command::new(&program)
            .arg("version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok();
        if !found {
            ui::fail(format!("{tool} not found"));
            bail!(
                "`{tool}` is not installed (or AGENTD_{} names it wrongly)",
                tool.to_uppercase()
            );
        }
    }
    let interactive =
        !args.yes && std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let mut target = args.target.clone();
    if target.context.is_none() {
        target.context = Some(pick_context(&target, interactive)?);
    }
    let cluster = Cluster::resolve(target)?;
    let existing = cluster.release_values()?;
    let first = existing.is_none();
    ui::banner(
        "agentd k8s up",
        &[
            ("cluster", &cluster.context),
            ("namespace", &cluster.namespace),
            ("release", &cluster.name),
        ],
    );
    // Asking is the guard against the wrong cluster: a first install
    // confirms where it goes, then asks what the flags leave open. A
    // namespace that still holds this install's keys (after `uninstall`) is
    // not somewhere new, so it is not asked about again.
    let returning = first && cluster.secret(&cluster.dp_key_secret())?.is_some();
    if returning {
        ui::ok(format!(
            "Reinstalling into the volume and keys `uninstall` kept {}",
            ui::dim(format!("Secret {}", cluster.dp_key_secret()))
        ));
    }
    if first && !returning {
        let question = format!(
            "Install agentd '{}' into cluster context '{}', namespace '{}'?",
            cluster.name, cluster.context, cluster.namespace
        );
        if args.yes {
            ui::ok(format!("{question} {}", ui::dim("yes (--yes)")));
        } else if !interactive {
            bail!("{question} No terminal to ask on; pass --yes to go ahead");
        } else if !dialoguer::Confirm::with_theme(ui::theme())
            .with_prompt(question)
            .default(true)
            .interact()
            .context("Failed to read the answer")?
        {
            bail!("nothing installed; pick another cluster with --context and --namespace");
        }
        ui::section("Setup");
        if interactive {
            ask_missing(&mut args, &cluster)?;
        }
    }
    let mut values = existing.clone().unwrap_or_else(|| json!({}));
    let was_ha = values.pointer("/ha/enabled").and_then(Value::as_bool) == Some(true);
    if !first && args.ha && !was_ha {
        bail!(
            "`{}` runs as one pod; an install cannot switch to --ha (they keep their data \
             differently). Install an HA one under another --name",
            cluster.name
        );
    }
    let ha = args.ha || was_ha;
    if ha {
        let store = args
            .store
            .as_deref()
            .or_else(|| values.pointer("/store").and_then(Value::as_str))
            .unwrap_or_default();
        if !ha_store_ok(store) {
            bail!(
                "--ha needs --store with an object store all pods share, such as s3://bucket/agentd"
            );
        }
    }
    cluster.ensure_namespace()?;

    // Credentials: keep whatever the release authenticates with; otherwise an
    // API key in a Secret of ours, made once.
    let has_auth = |v: &Value| {
        let s = |p: &str| {
            v.pointer(p)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        };
        s("/apiKeys/existingSecret")
            || v.pointer("/apiKeys/keys")
                .and_then(Value::as_array)
                .is_some_and(|k| !k.is_empty())
            || s("/jwksUrl")
            || s("/tls/clientCaSecret")
    };
    if !has_auth(&values) {
        let name = cluster.keys_secret();
        if cluster.secret(&name)?.is_none() {
            let mut data = serde_json::Map::new();
            data.insert(
                "api-keys".into(),
                Value::String(format!("app:{}\n", random_hex(24))),
            );
            cluster.apply_secret(&name, &data)?;
            ui::ok(format!(
                "Made an API key {}",
                ui::dim(format!("Secret {name}"))
            ));
        }
        set_path(&mut values, &["apiKeys", "existingSecret"], json!(name));
    }
    // The data plane key: its own Secret on a first install only (see the
    // decision at the top), with the link token an HA install's shard and
    // gateways share. A key already there is never replaced.
    if first {
        let name = cluster.dp_key_secret();
        let mut data = cluster.secret(&name)?.unwrap_or_default();
        let made = complete_dp_secret(&mut data);
        if made {
            cluster.apply_secret(&name, &data)?;
            ui::ok(format!(
                "Made the data plane key {}",
                ui::dim(format!("Secret {name}"))
            ));
        }
        set_path(&mut values, &["dpKey", "existingSecret"], json!(name));
    }
    if ha {
        set_path(&mut values, &["ha", "enabled"], json!(true));
    }
    if args.env_secrets {
        let mut data = serde_json::Map::new();
        // The variables `agentd serve --env-secrets` pushes as install keys.
        let names: Vec<&str> = crate::serve::ENV_PROVIDERS
            .iter()
            .map(|(v, _)| *v)
            .collect();
        for key in &names {
            if let Ok(v) = std::env::var(key)
                && !v.is_empty()
            {
                data.insert((*key).to_string(), Value::String(v));
            }
        }
        if data.is_empty() {
            bail!("--env-secrets: none of {} is set here", names.join(", "));
        }
        let name = cluster.provider_keys_secret();
        let found: Vec<String> = data.keys().cloned().collect();
        cluster.apply_secret(&name, &data)?;
        ui::ok(format!(
            "Copied {} {}",
            found.join(", "),
            ui::dim(format!("Secret {name}"))
        ));
        add_env_from(&mut values, &name);
        set_path(&mut values, &["envSecrets"], json!(true));
    }
    let flags: [(&[&str], Option<Value>); 11] = [
        (
            &["ha", "executor", "replicas"],
            args.executors.map(Value::from),
        ),
        (
            &["ha", "gateway", "replicas"],
            args.gateways.map(Value::from),
        ),
        (&["storeEnvSecret"], args.store_secret.map(Value::from)),
        (&["image", "tag"], args.image_tag.map(Value::from)),
        (&["store"], args.store.map(Value::from)),
        (&["groupLabel"], args.group_label.map(Value::from)),
        (&["publicUrl"], args.public_url.map(Value::from)),
        // In HA, slots are per executor and the budget per shard node.
        (
            if ha {
                &["ha", "executor", "slots"]
            } else {
                &["slots"]
            },
            args.slots.map(Value::from),
        ),
        (
            if ha {
                &["ha", "shard", "memoryBudgetMb"]
            } else {
                &["memoryBudgetMb"]
            },
            args.memory_budget_mb.map(Value::from),
        ),
        (
            &["persistence", "storageClass"],
            args.storage_class.map(Value::from),
        ),
        (&["persistence", "size"], args.storage_size.map(Value::from)),
    ];
    for (path, value) in flags {
        if let Some(value) = value {
            set_path(&mut values, path, value);
        }
    }

    let version = args.chart_version.clone().or_else(|| {
        // A published chart carries the binary's release; a local one has
        // no version to pick.
        args.chart
            .starts_with("oci://")
            .then(|| env!("CARGO_PKG_VERSION").to_string())
    });
    let mut cmd = cluster.helm();
    cmd.args(["upgrade", "--install", &cluster.name, &args.chart]);
    cmd.args(["--wait", "--timeout", &args.timeout]);
    if let Some(v) = &version {
        cmd.args(["--version", v]);
    }
    cmd.args(["--values", "-"]);
    for file in &args.values {
        cmd.arg("--values").arg(file);
    }
    for value in &args.set {
        cmd.args(["--set", value]);
    }
    ui::section(if first { "Installing" } else { "Updating" });
    let child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Failed to run helm")?;
    let out = wait_for_rollout(&cluster, child, &values, version.as_deref())?;
    if !out.status.success() {
        eprint!("{}", String::from_utf8_lossy(&out.stdout));
        eprint!("{}", String::from_utf8_lossy(&out.stderr));
        bail!(
            "`helm upgrade --install` failed; see above. `agentd k8s status` and \
             `agentd k8s logs` show what the pods are doing"
        );
    }

    let applied = cluster.release_values()?.unwrap_or_default();
    let tls = applied
        .pointer("/tls/secretName")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    let spinner = ui::Spinner::start("Waiting for /health");
    let mut health = cluster.health(tls);
    for _ in 0..10 {
        if health.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
        health = cluster.health(tls);
    }
    match health {
        Ok(_) => spinner.done("agentd answers /health"),
        Err(e) => {
            spinner.failed("agentd does not answer /health");
            bail!("agentd does not answer /health: {e}. See `agentd k8s logs`");
        }
    }

    let flags = target_flags(&args.target);
    let mut rows = vec![
        (
            "In cluster",
            ui::cmd(format!(
                "http://{}.{}.svc:{API_PORT}",
                cluster.fullname(),
                cluster.namespace
            ))
            .to_string(),
        ),
        (
            "From here",
            ui::cmd(format!("agentd k8s port-forward{flags}")).to_string(),
        ),
    ];
    if cluster.api_key()?.is_some() {
        rows.push((
            "API key",
            ui::cmd(format!("agentd k8s key{flags}")).to_string(),
        ));
    }
    rows.push(("Push agents", ui::cmd("agentd push ./agents").to_string()));
    rows.push((
        "Status",
        ui::cmd(format!("agentd k8s status{flags}")).to_string(),
    ));
    ui::summary(
        if ha {
            "agentd HA is running"
        } else {
            "agentd is running"
        },
        &format!("in {}/{}", cluster.context, cluster.namespace),
        &rows,
    );
    ui::note(format!(
        "With the port-forward running: {} and {}",
        ui::cmd(format!("export AGENTD_URL=http://127.0.0.1:{API_PORT}")),
        ui::cmd(format!("export AGENTD_API_KEY=$(agentd k8s key{flags})"))
    ));
    Ok(())
}

/// Feed helm its values and wait for it, with a spinner that shows each
/// workload's ready pods (as `everruns k8s up` does).
fn wait_for_rollout(
    cluster: &Cluster,
    mut child: std::process::Child,
    values: &Value,
    version: Option<&str>,
) -> Result<std::process::Output> {
    child
        .stdin
        .take()
        .context("helm has no stdin")?
        .write_all(values.to_string().as_bytes())?;
    let spinner = ui::Spinner::start(match version {
        Some(v) => format!("Applying chart {v} and waiting for the pods"),
        None => "Applying the chart and waiting for the pods".to_string(),
    });
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watcher = {
        let stop = stop.clone();
        let cluster = Cluster {
            name: cluster.name.clone(),
            namespace: cluster.namespace.clone(),
            context: cluster.context.clone(),
        };
        let bar = spinner.handle();
        let base = bar.message();
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                if let Some(now) = workloads(&cluster) {
                    bar.set_message(format!("{base}  {}", ui::dim(progress_line(&now))));
                }
                for _ in 0..20 {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        })
    };
    let out = child.wait_with_output().context("Failed to run helm")?;
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = watcher.join();
    if !out.status.success() {
        spinner.failed("helm upgrade --install failed");
        return Ok(out);
    }
    spinner.done("Chart applied");
    for w in workloads(cluster).unwrap_or_default() {
        ui::ok(format!(
            "{:<12} {}",
            w.name,
            ui::dim(format!("{}/{} ready", w.ready, w.want))
        ));
    }
    Ok(out)
}

#[derive(Debug, PartialEq)]
struct Workload {
    name: String,
    ready: u64,
    want: u64,
}

fn workloads(cluster: &Cluster) -> Option<Vec<Workload>> {
    let out = cluster
        .kubectl()
        .args([
            "get",
            "deployments,statefulsets",
            "--selector",
            &cluster.selector(),
            "--output",
            "json",
        ])
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let list: Value = serde_json::from_slice(&out.stdout).ok()?;
    Some(parse_workloads(&list))
}

/// Ready counts by component; the one-pod install has none and goes by name.
fn parse_workloads(list: &Value) -> Vec<Workload> {
    let mut found: Vec<Workload> = list["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| Workload {
            name: item["metadata"]["labels"]["app.kubernetes.io/component"]
                .as_str()
                .or_else(|| item["metadata"]["name"].as_str())
                .unwrap_or("?")
                .to_string(),
            ready: item["status"]["readyReplicas"].as_u64().unwrap_or(0),
            want: item["spec"]["replicas"].as_u64().unwrap_or(1),
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// Waiting ones first, so the spinner shows what holds things up.
fn progress_line(workloads: &[Workload]) -> String {
    let mut sorted: Vec<&Workload> = workloads.iter().collect();
    sorted.sort_by_key(|w| w.ready >= w.want);
    sorted
        .iter()
        .map(|w| format!("{} {}/{}", w.name, w.ready, w.want))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The context to install into: the one given, else the current one when the
/// release is already there or there is nothing to choose, else a pick
/// (defaulting to the current one), as `everruns k8s up` does.
fn pick_context(target: &Target, interactive: bool) -> Result<String> {
    let out = Command::new(kubectl_program())
        .args(["config", "get-contexts", "--output", "name"])
        .output()
        .context("Failed to run kubectl; is it installed?")?;
    let contexts: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    let current = Command::new(kubectl_program())
        .args(["config", "current-context"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|c| contexts.contains(c));
    if contexts.is_empty() {
        bail!("No Kubernetes contexts. Create a cluster or add one to kubeconfig");
    }
    if let Some(current) = &current {
        let here = Cluster {
            name: target.name.clone(),
            namespace: target.namespace.clone(),
            context: current.clone(),
        };
        if !interactive || contexts.len() == 1 || here.release_values()?.is_some() {
            return Ok(current.clone());
        }
    } else if contexts.len() == 1 {
        return Ok(contexts[0].clone());
    } else if !interactive {
        bail!("No current Kubernetes context. Pick one with --context <name>");
    }
    let default = current
        .as_ref()
        .and_then(|c| contexts.iter().position(|x| x == c))
        .unwrap_or(0);
    let index = dialoguer::Select::with_theme(ui::theme())
        .with_prompt("Kubernetes context")
        .items(&contexts)
        .default(default)
        .interact()
        .context("Failed to read the cluster choice")?;
    Ok(contexts[index].clone())
}

fn status(cluster: &Cluster) -> Result<()> {
    println!("Context    {}", cluster.context);
    println!("Namespace  {}", cluster.namespace);
    let Some(values) = cluster.release_values()? else {
        println!(
            "Release    {} not installed (`agentd k8s up`)",
            cluster.name
        );
        return Ok(());
    };
    let out = cluster
        .helm()
        .args(["status", &cluster.name, "--output", "json"])
        .output()
        .context("Failed to run helm")?;
    let release: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    println!(
        "Release    {} ({}, chart {} revision {})",
        cluster.name,
        release["info"]["status"].as_str().unwrap_or("?"),
        release["chart"]["metadata"]["version"]
            .as_str()
            .unwrap_or("?"),
        release["version"].as_u64().unwrap_or(0),
    );
    let tls = values
        .pointer("/tls/secretName")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    match cluster.health(tls) {
        Ok(body) => println!("Health     ok {body}"),
        Err(e) => println!("Health     no answer: {e}"),
    }
    let _ = cluster
        .kubectl()
        .args(["get", "pods,pvc", "--selector", &cluster.selector()])
        .status();
    Ok(())
}

fn destroy(cluster: &Cluster, yes: bool) -> Result<()> {
    if !yes {
        if !std::io::stdin().is_terminal() {
            bail!("destroy deletes the install's sessions and keys; pass --yes to confirm");
        }
        let agreed = dialoguer::Confirm::with_theme(ui::theme())
            .with_prompt(format!(
                "Delete agentd '{}' in cluster context '{}', namespace '{}', with its sessions, \
                 history and keys?",
                cluster.name, cluster.context, cluster.namespace
            ))
            .default(false)
            .interact()
            .context("Failed to read the answer")?;
        if !agreed {
            bail!("nothing deleted");
        }
    }
    if cluster.release_values()?.is_some() {
        run_quiet(
            cluster.helm().args(["uninstall", &cluster.name, "--wait"]),
            "helm uninstall",
        )?;
    }
    let selector = cluster.selector();
    run_quiet(
        cluster.kubectl().args([
            "delete",
            "pvc,secret",
            "--selector",
            &selector,
            "--ignore-not-found",
            "--wait",
        ]),
        "kubectl delete",
    )?;
    // The StatefulSet labels its volume claim with its selector, and `up`
    // labels its Secrets the same way, so the selector above finds both.
    let left = cluster
        .kubectl()
        .args(["get", "all,pvc,secret,configmap", "--output", "name"])
        .output()
        .context("Failed to run kubectl")?;
    let others = String::from_utf8_lossy(&left.stdout)
        .lines()
        .filter(|l| !l.contains("kube-root-ca.crt") && !l.trim().is_empty())
        .count();
    if others == 0 && cluster.namespace != "default" {
        run_quiet(
            Command::new(kubectl_program()).args([
                "--context",
                &cluster.context,
                "delete",
                "namespace",
                &cluster.namespace,
                "--ignore-not-found",
            ]),
            "kubectl delete namespace",
        )?;
        println!(
            "Deleted {} and namespace {}",
            cluster.name, cluster.namespace
        );
    } else {
        println!(
            "Deleted {}; namespace {} kept, other things are in it",
            cluster.name, cluster.namespace
        );
    }
    Ok(())
}

fn kubectl_program() -> String {
    std::env::var("AGENTD_KUBECTL").unwrap_or_else(|_| "kubectl".to_string())
}

fn helm_program() -> String {
    std::env::var("AGENTD_HELM").unwrap_or_else(|_| "helm".to_string())
}

fn run_quiet(cmd: &mut Command, what: &str) -> Result<()> {
    let out = cmd
        .output()
        .with_context(|| format!("Failed to run {what}"))?;
    if !out.status.success() {
        bail!(
            "`{what}` failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn exit_ok(status: std::process::ExitStatus, what: &str) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        bail!("`{what}` exited with {status}")
    }
}

/// The chart's `agentd.fullname`: the release name when it already says
/// agentd, else `<release>-agentd`, at most 63 characters.
fn fullname(release: &str) -> String {
    let name = if release.contains("agentd") {
        release.to_string()
    } else {
        format!("{release}-agentd")
    };
    name.chars()
        .take(63)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string()
}

/// The secret of the first `id:secret` line.
fn first_key_secret(keys: &str) -> Option<String> {
    keys.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .and_then(|l| l.split_once(':'))
        .map(|(_, secret)| secret.to_string())
}

/// Ask a first install's shape, its object store and its model keys,
/// where the flags leave them open. Credentials typed here go straight into
/// a Secret in the namespace.
fn ask_missing(args: &mut UpArgs, cluster: &Cluster) -> Result<()> {
    use dialoguer::{Confirm, Input, Password, Select};
    if !args.ha && args.store.is_none() {
        let shape = Select::with_theme(ui::theme())
            .with_prompt("How should agentd run?")
            .items([
                "One pod: simplest; sessions live on its volume",
                "High availability: a 3-node shard, executors and gateways over S3",
            ])
            .default(0)
            .interact()?;
        args.ha = shape == 1;
    }
    if args.ha && args.store.is_none() {
        let store: String = Input::with_theme(ui::theme())
            .with_prompt("S3 location for history and snapshots (s3://bucket/prefix)")
            .validate_with(|s: &String| {
                if s.starts_with("s3://") && s.len() > 5 {
                    Ok(())
                } else {
                    Err("an s3://bucket/prefix URL")
                }
            })
            .interact_text()?;
        args.store = Some(store);
    }
    if args
        .store
        .as_deref()
        .is_some_and(|s| s.starts_with("s3://"))
        && args.store_secret.is_none()
    {
        let from_shell = ["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"]
            .iter()
            .all(|v| std::env::var(v).is_ok_and(|v| !v.is_empty()));
        let mut choices = Vec::new();
        if from_shell {
            choices.push("Use the AWS_* variables in this shell");
        }
        choices.push("Type the access key now");
        choices.push("None: the pods get credentials another way (IAM role, --set env)");
        let pick = choices[Select::with_theme(ui::theme())
            .with_prompt("S3 credentials")
            .items(&choices)
            .default(0)
            .interact()?];
        let mut data = serde_json::Map::new();
        let mut put = |k: &str, v: String| {
            if !v.is_empty() {
                data.insert(k.into(), Value::String(v));
            }
        };
        if pick.starts_with("Use") {
            for var in [
                "AWS_ACCESS_KEY_ID",
                "AWS_SECRET_ACCESS_KEY",
                "AWS_SESSION_TOKEN",
                "AWS_REGION",
                "AWS_ENDPOINT",
                "AWS_ENDPOINT_URL",
                "AWS_ALLOW_HTTP",
            ] {
                put(var, std::env::var(var).unwrap_or_default());
            }
        } else if pick.starts_with("Type") {
            let endpoint: String = Input::with_theme(ui::theme())
                .with_prompt(
                    "Endpoint (empty for AWS; e.g. https://<account>.r2.cloudflarestorage.com)",
                )
                .allow_empty(true)
                .interact_text()?;
            let region: String = Input::with_theme(ui::theme())
                .with_prompt("Region")
                .default("us-east-1".into())
                .interact_text()?;
            let id: String = Input::with_theme(ui::theme())
                .with_prompt("Access key ID")
                .interact_text()?;
            let secret = Password::with_theme(ui::theme())
                .with_prompt("Secret access key")
                .interact()?;
            if endpoint.starts_with("http://") {
                put("AWS_ALLOW_HTTP", "true".into());
            }
            put("AWS_ENDPOINT", endpoint);
            put("AWS_REGION", region);
            put("AWS_ACCESS_KEY_ID", id);
            put("AWS_SECRET_ACCESS_KEY", secret);
        }
        if !data.is_empty() {
            cluster.ensure_namespace()?;
            let name = cluster.store_secret();
            cluster.apply_secret(&name, &data)?;
            ui::ok(format!(
                "Saved the S3 settings {}",
                ui::dim(format!("Secret {name}"))
            ));
            args.store_secret = Some(name);
        }
    }
    if !args.env_secrets {
        let found: Vec<&str> = crate::serve::ENV_PROVIDERS
            .iter()
            .map(|(v, _)| *v)
            .filter(|v| std::env::var(v).is_ok_and(|v| !v.is_empty()))
            .collect();
        if !found.is_empty() {
            args.env_secrets = Confirm::with_theme(ui::theme())
                .with_prompt(format!(
                    "Copy {} from this shell so agents can call those providers?",
                    found.join(", ")
                ))
                .default(true)
                .interact()?;
        }
    }
    Ok(())
}

/// An HA install's store must be one every pod reaches.
fn ha_store_ok(store: &str) -> bool {
    !store.is_empty() && !store.starts_with("file:") && !store.starts_with("memory:")
}

/// Add what the data plane key Secret lacks: `dp-key` (32 random bytes,
/// base64) and `link-token`. Never replaces an entry; true when it added one.
fn complete_dp_secret(data: &mut serde_json::Map<String, Value>) -> bool {
    let mut added = false;
    for (key, make) in [
        (
            "dp-key",
            (|| base64::engine::general_purpose::STANDARD.encode(rand::random::<[u8; 32]>()))
                as fn() -> String,
        ),
        ("link-token", || random_hex(32)),
    ] {
        if data
            .get(key)
            .and_then(Value::as_str)
            .is_none_or(str::is_empty)
        {
            data.insert(key.into(), Value::String(make()));
            added = true;
        }
    }
    added
}

fn random_hex(bytes: usize) -> String {
    (0..bytes)
        .map(|_| format!("{:02x}", rand::random::<u8>()))
        .collect()
}

fn set_path(values: &mut Value, path: &[&str], value: Value) {
    let mut at = values;
    for key in &path[..path.len() - 1] {
        if !at[*key].is_object() {
            at[*key] = json!({});
        }
        at = &mut at[*key];
    }
    at[path[path.len() - 1]] = value;
}

/// Add `secretRef: name` to `envFrom` unless it is there.
fn add_env_from(values: &mut Value, name: &str) {
    let entry = json!({ "secretRef": { "name": name } });
    match values["envFrom"].as_array_mut() {
        Some(list) if list.contains(&entry) => {}
        Some(list) => list.push(entry),
        None => values["envFrom"] = json!([entry]),
    }
}

/// The flags that name a non-default install, for the commands `up` prints.
fn target_flags(target: &Target) -> String {
    let mut s = String::new();
    if target.name != "agentd" {
        s.push_str(&format!(" --name {}", target.name));
    }
    if target.namespace != "agentd" {
        s.push_str(&format!(" --namespace {}", target.namespace));
    }
    if let Some(c) = &target.context {
        s.push_str(&format!(" --context {c}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workloads_read_ready_counts_by_component() {
        let list = json!({ "items": [
            { "metadata": { "name": "agentd-shard",
                "labels": { "app.kubernetes.io/component": "shard" } },
              "spec": { "replicas": 3 }, "status": { "readyReplicas": 3 } },
            { "metadata": { "name": "agentd-gateway",
                "labels": { "app.kubernetes.io/component": "gateway" } },
              "spec": { "replicas": 2 }, "status": {} },
            { "metadata": { "name": "agentd" }, "spec": {}, "status": {} },
        ]});
        let w = parse_workloads(&list);
        assert_eq!(
            w.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(),
            ["agentd", "gateway", "shard"]
        );
        assert_eq!(progress_line(&w), "agentd 0/1 · gateway 0/2 · shard 3/3");
    }

    #[test]
    fn fullname_matches_the_chart() {
        assert_eq!(fullname("agentd"), "agentd");
        assert_eq!(fullname("my-agentd"), "my-agentd");
        assert_eq!(fullname("prod"), "prod-agentd");
        let long = "x".repeat(70);
        assert_eq!(fullname(&long).len(), 63);
    }

    #[test]
    fn first_key_secret_skips_blank_and_comment_lines() {
        assert_eq!(first_key_secret("app:abc\nother:def\n"), Some("abc".into()));
        assert_eq!(
            first_key_secret("\n# keys\n app:abc \n"),
            Some("abc".into())
        );
        assert_eq!(first_key_secret("no-colon\n"), None);
        assert_eq!(first_key_secret(""), None);
    }

    #[test]
    fn set_path_keeps_siblings_and_replaces_scalars() {
        let mut v = json!({ "image": { "repository": "r" }, "store": 1 });
        set_path(&mut v, &["image", "tag"], json!("latest"));
        set_path(&mut v, &["store", "x"], json!("y"));
        assert_eq!(
            v,
            json!({ "image": { "repository": "r", "tag": "latest" }, "store": { "x": "y" } })
        );
    }

    #[test]
    fn env_from_is_added_once_and_keeps_others() {
        let mut v = json!({ "envFrom": [{ "configMapRef": { "name": "c" } }] });
        add_env_from(&mut v, "k");
        add_env_from(&mut v, "k");
        assert_eq!(
            v["envFrom"],
            json!([{ "configMapRef": { "name": "c" } }, { "secretRef": { "name": "k" } }])
        );
        let mut empty = json!({});
        add_env_from(&mut empty, "k");
        assert_eq!(empty["envFrom"], json!([{ "secretRef": { "name": "k" } }]));
    }

    #[test]
    fn random_hex_is_long_enough_for_an_api_key() {
        // agentd refuses key secrets shorter than 24 characters.
        let key = random_hex(24);
        assert_eq!(key.len(), 48);
        assert!(key.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(key, random_hex(24));
    }

    #[test]
    fn dp_secret_is_completed_never_replaced() {
        let mut data = serde_json::Map::new();
        data.insert("dp-key".into(), json!("kept"));
        assert!(complete_dp_secret(&mut data));
        assert_eq!(data["dp-key"], json!("kept"));
        assert_eq!(data["link-token"].as_str().unwrap().len(), 64);
        let before = data.clone();
        assert!(!complete_dp_secret(&mut data));
        assert_eq!(data, before);

        let mut empty = serde_json::Map::new();
        assert!(complete_dp_secret(&mut empty));
        let key = base64::engine::general_purpose::STANDARD
            .decode(empty["dp-key"].as_str().unwrap())
            .unwrap();
        assert_eq!(key.len(), 32);
    }

    #[test]
    fn ha_needs_a_shared_store() {
        assert!(ha_store_ok("s3://bucket/agentd"));
        assert!(!ha_store_ok(""));
        assert!(!ha_store_ok("file:///data/store"));
        assert!(!ha_store_ok("memory://"));
    }

    #[test]
    fn target_flags_name_only_non_defaults() {
        let t = |name: &str, ns: &str, ctx: Option<&str>| Target {
            name: name.into(),
            namespace: ns.into(),
            context: ctx.map(Into::into),
        };
        assert_eq!(target_flags(&t("agentd", "agentd", None)), "");
        assert_eq!(
            target_flags(&t("a", "b", Some("kind-x"))),
            " --name a --namespace b --context kind-x"
        );
    }
}
