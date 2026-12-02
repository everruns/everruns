//! Bounded, declarative setup. Compilation produces an ordinary agent package;
//! setup never executes code, resolves credentials or grants capabilities.
use super::{AgentPackage, Manifest, Result, error};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MAX_SETUP_BYTES: usize = 64 * 1024;

fn credential_key(key: &str) -> bool {
    let compact: String = key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    super::sensitive_key(key)
        || [
            "apikey",
            "privatekey",
            "accesskey",
            "sshkey",
            "signingkey",
            "credential",
        ]
        .iter()
        .any(|name| compact.contains(name))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
/// Declarative inputs and bindings that configure a portable agent package.
pub struct Setup {
    #[cfg_attr(feature = "openapi", schema(example = 1))]
    pub version: u32,
    /// Object JSON Schema. Remote references and executable form widgets are forbidden.
    #[cfg_attr(feature = "openapi", schema(example = json!({"type":"object","properties":{"owner":{"type":"string"}}})))]
    pub inputs: Value,
    /// Optional author guidance displayed as text, never executed.
    #[serde(default)]
    #[cfg_attr(
        feature = "openapi",
        schema(example = "Choose the owner and review connections before starting.")
    )]
    pub guidance: String,
    /// Explicit JSON pointers into authored configuration; never credentials or host bindings.
    #[serde(default)]
    pub bindings: Vec<SetupBinding>,
    /// Local Slack conversation bindings. They are applied by the host, never exported as credentials.
    #[serde(default)]
    pub conversations: Vec<SetupConversation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
/// Route a declared schedule to a destination Slack conversation.
pub struct SetupConversation {
    #[cfg_attr(feature = "openapi", schema(example = "slack_channel"))]
    pub input: String,
    #[cfg_attr(feature = "openapi", schema(example = "housekeeping"))]
    pub channel: String,
    #[serde(default)]
    pub triggers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
/// Copy one validated setup answer into an authored package destination.
pub struct SetupBinding {
    #[cfg_attr(feature = "openapi", schema(example = "agent_name"))]
    pub input: String,
    #[cfg_attr(feature = "openapi", schema(example = "/name"))]
    pub path: String,
    /// Map repository names to repository capability entries with the stated access.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_access: Option<String>,
}

impl Setup {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1
            || serde_json::to_vec(self)
                .map_err(|e| error("setup", e))?
                .len()
                > MAX_SETUP_BYTES
        {
            return Err(error(
                "setup",
                "unsupported setup version or setup exceeds 64 KiB",
            ));
        }
        let properties = self
            .inputs
            .get("properties")
            .and_then(Value::as_object)
            .ok_or_else(|| error("setup.inputs", "expected an object schema with properties"))?;
        if self.inputs.get("type") != Some(&json!("object"))
            || properties.len() > 32
            || self.bindings.len() > 64
        {
            return Err(error(
                "setup.inputs",
                "expected an object schema with at most 32 inputs and 64 bindings",
            ));
        }
        if properties.keys().any(|key| {
            credential_key(key)
                || matches!(key.as_str(), "__proto__" | "constructor" | "prototype")
                || key.is_empty()
                || key.len() > 64
                || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        }) {
            return Err(error(
                "setup.inputs",
                "use bounded non-credential input names",
            ));
        }
        for property in properties.values() {
            if let Some(picker) = property.get("x-everruns-picker")
                && (!matches!(picker.as_str(), Some("github.repositories" | "agents"))
                    || property.get("type") != Some(&json!("array"))
                    || property.pointer("/items/type") != Some(&json!("string")))
            {
                return Err(error(
                    "setup.inputs",
                    "unsupported picker or picker input type",
                ));
            }
        }
        // THREAT[TM-ADOPTION-002]: schemas are data, never executable or remotely resolved.
        fn bounded(value: &Value, depth: usize) -> bool {
            if depth > 16 {
                return false;
            }
            match value {
                Value::Object(map) => map.iter().all(|(key, value)| {
                    !matches!(
                        key.as_str(),
                        "$ref"
                            | "$schema"
                            | "$dynamicRef"
                            | "$recursiveRef"
                            | "pattern"
                            | "patternProperties"
                            | "contentSchema"
                            | "oneOf"
                            | "anyOf"
                            | "allOf"
                            | "not"
                            | "if"
                            | "then"
                            | "else"
                            | "writeOnly"
                            | "dependencies"
                            | "dependentSchemas"
                            | "prefixItems"
                    ) && (key != "additionalProperties" || value.is_boolean())
                        && (key != "properties"
                            || value.as_object().is_some_and(|properties| {
                                properties.keys().all(|key| {
                                    !credential_key(key)
                                        && !matches!(
                                            key.as_str(),
                                            "__proto__" | "constructor" | "prototype"
                                        )
                                })
                            }))
                        && bounded(value, depth + 1)
                }),
                Value::Array(items) => {
                    items.len() <= 64 && items.iter().all(|v| bounded(v, depth + 1))
                }
                _ => true,
            }
        }
        if !bounded(&self.inputs, 0) {
            return Err(error(
                "setup.inputs",
                "references, regexes, dependencies, dynamic object maps and oversized schemas are not supported",
            ));
        }
        // A tiny schema can otherwise ask a form renderer to create billions of
        // array rows, or multiply nested defaults. Bound the expanded form too.
        fn nodes(value: &Value) -> usize {
            1 + match value {
                Value::Object(map) => map.values().map(nodes).sum(),
                Value::Array(items) => items.iter().map(nodes).sum(),
                _ => 0,
            }
        }
        fn form_cost(schema: &Value) -> usize {
            let properties = schema
                .get("properties")
                .and_then(Value::as_object)
                .map_or(0, |map| {
                    map.values()
                        .map(form_cost)
                        .fold(0usize, usize::saturating_add)
                });
            let rows = schema
                .get("minItems")
                .and_then(Value::as_u64)
                .map_or(1, |n| usize::try_from(n).unwrap_or(usize::MAX))
                .max(
                    schema
                        .get("default")
                        .and_then(Value::as_array)
                        .map_or(1, Vec::len),
                );
            let item_cost = schema.get("items").map_or_else(
                || {
                    usize::from(
                        schema.get("minItems").is_some()
                            || schema.get("type") == Some(&json!("array")),
                    )
                },
                form_cost,
            );
            1usize
                .saturating_add(properties)
                .saturating_add(rows.saturating_mul(item_cost))
                .max(schema.get("default").map_or(0, nodes))
        }
        if form_cost(&self.inputs) > 256 {
            return Err(error(
                "setup.inputs",
                "expanded setup form exceeds 256 fields",
            ));
        }
        jsonschema::draft202012::options()
            .offline()
            .build(&self.inputs)
            .map_err(|_| error("setup.inputs", "invalid JSON Schema"))?;
        for binding in &self.bindings {
            if !properties.contains_key(&binding.input)
                || !allowed_path(&binding.path)
                || binding.repository_access.as_ref().is_some_and(|access| {
                    !matches!(access.as_str(), "read" | "write")
                        || !binding.path.ends_with("/config/repositories")
                })
            {
                return Err(error(
                    "setup.bindings",
                    "unknown input or unsupported destination",
                ));
            }
        }
        if self.conversations.len() > 32
            || self.conversations.iter().any(|binding| {
                !properties.contains_key(&binding.input) || binding.triggers.len() > 32
            })
        {
            return Err(error(
                "setup.conversations",
                "unknown input or too many conversation bindings",
            ));
        }
        Ok(())
    }

    pub fn answers(&self, answers: &Value) -> Result<Value> {
        self.validate()?;
        let mut values = answers
            .as_object()
            .cloned()
            .ok_or_else(|| error("setup.answers", "expected an object"))?;
        let properties = self.inputs["properties"]
            .as_object()
            .expect("validated properties");
        if values.keys().any(|key| !properties.contains_key(key)) {
            return Err(error("setup.answers", "unknown input"));
        }
        for (key, schema) in properties {
            if !values.contains_key(key)
                && let Some(default) = schema.get("default")
            {
                values.insert(key.clone(), default.clone());
            }
        }
        let values = Value::Object(values);
        fn credential_field(value: &Value) -> bool {
            match value {
                Value::Object(map) => map
                    .iter()
                    .any(|(key, value)| credential_key(key) || credential_field(value)),
                Value::Array(items) => items.iter().any(credential_field),
                _ => false,
            }
        }
        if credential_field(&values) {
            return Err(error(
                "setup.answers",
                "configure credentials through secure connection setup",
            ));
        }
        if serde_json::to_vec(&values)
            .map_err(|e| error("setup.answers", e))?
            .len()
            > MAX_SETUP_BYTES
        {
            return Err(error("setup.answers", "answers exceed 64 KiB"));
        }
        let validator = jsonschema::draft202012::options()
            .offline()
            .build(&self.inputs)
            .map_err(|_| error("setup.inputs", "invalid schema"))?;
        // Do not echo values into validation errors, including credentials pasted by mistake.
        if let Some(failure) = validator.iter_errors(&values).next() {
            return Err(error(
                format!("setup.answers{}", failure.instance_path()),
                "value does not satisfy the setup schema",
            ));
        }
        Ok(values)
    }
}

fn allowed_path(path: &str) -> bool {
    if path.split('/').any(|part| {
        credential_key(part) || matches!(part, "__proto__" | "constructor" | "prototype")
    }) {
        return false;
    }
    if let Some(rest) = path.strip_prefix("/agents/") {
        let Some((index, suffix)) = rest.split_once('/') else {
            return false;
        };
        return index.parse::<usize>().is_ok()
            && !suffix.starts_with("agents/")
            && allowed_path(&format!("/{suffix}"));
    }
    if matches!(
        path,
        "/name" | "/display_name" | "/description" | "/members" | "/model" | "/harness"
    ) {
        return true;
    }
    let parts: Vec<_> = path.split('/').collect();
    matches!(parts.as_slice(), ["", "capabilities", index, "config", ..] if index.parse::<usize>().is_ok())
        || matches!(parts.as_slice(), ["", "triggers", _, "config", key] if matches!(*key, "cron_expression" | "timezone" | "message" | "repositories"))
}

impl AgentPackage {
    /// Resolve a template without side effects. Host APIs subsequently enforce all normal policies.
    pub fn configure(&self, answers: &Value) -> Result<Self> {
        let Some(setup) = &self.manifest.setup else {
            return Ok(self.clone());
        };
        let values = setup.answers(answers)?;
        for binding in &setup.conversations {
            if self
                .manifest
                .channels
                .get(&binding.channel)
                .is_none_or(|channel| channel.channel_type != "slack")
                || binding.triggers.iter().any(|name| {
                    self.manifest
                        .triggers
                        .get(name)
                        .is_none_or(|trigger| trigger.trigger_type != "schedule")
                })
            {
                return Err(error(
                    "setup.conversations",
                    "conversation bindings require a declared Slack channel and schedule triggers",
                ));
            }
            let conversation = values
                .get(&binding.input)
                .and_then(Value::as_str)
                .ok_or_else(|| error("setup.conversations", "select a Slack conversation"))?;
            if conversation.len() < 2
                || conversation.len() > 64
                || !conversation.starts_with('C')
                || !conversation.chars().all(|c| c.is_ascii_alphanumeric())
            {
                return Err(error("setup.conversations", "expected a Slack channel ID"));
            }
        }
        let mut authored = serde_json::to_value(&self.manifest).map_err(|e| error("setup", e))?;
        for binding in &setup.bindings {
            let Some(value) = values.get(&binding.input) else {
                continue;
            };
            if binding.path == "/members" && authored.get("members").is_none() {
                authored["members"] = json!([]);
            }
            let target = authored
                .pointer_mut(&binding.path)
                .ok_or_else(|| error("setup.bindings", "destination does not exist"))?;
            *target = if let Some(access) = &binding.repository_access {
                Value::Array(
                    value
                        .as_array()
                        .ok_or_else(|| error("setup.bindings", "expected repository names"))?
                        .iter()
                        .map(|repository| {
                            let name = repository.as_str().ok_or_else(|| {
                                error("setup.bindings", "expected repository names")
                            })?;
                            let parts: Vec<_> = name.split('/').collect();
                            if parts.len() != 2
                                || parts.iter().any(|part| {
                                    part.is_empty()
                                        || matches!(*part, "." | "..")
                                        || part.len() > 100
                                        || !part.chars().all(|c| {
                                            c.is_ascii_alphanumeric()
                                                || matches!(c, '-' | '_' | '.')
                                        })
                                })
                            {
                                return Err(error(
                                    "setup.bindings",
                                    "expected owner/repository names",
                                ));
                            }
                            Ok(json!({"repo":name,"access":access}))
                        })
                        .collect::<Result<Vec<_>>>()?,
                )
            } else {
                value.clone()
            };
        }
        let mut manifest: Manifest = serde_json::from_value(authored)
            .map_err(|_| error("setup.bindings", "answer is incompatible with destination"))?;
        manifest.setup = None;
        // Selecting existing team members replaces the bundled fallback. Do not
        // edit shared agents or install an unused implementation worker.
        if setup.bindings.iter().any(|binding| {
            binding.path == "/members"
                && values
                    .get(&binding.input)
                    .and_then(Value::as_array)
                    .is_some_and(|members| !members.is_empty())
        }) {
            manifest.agents.clear();
        }
        // JSON data is framed separately from authored behavior. No arbitrary text substitution,
        // shell expansion or credential resolution. Each worker gets the same explicit configuration.
        let ordered: BTreeMap<_, _> = values
            .as_object()
            .expect("validated answers")
            .iter()
            .collect();
        let context = format!(
            "\n\n## Adoption configuration\nUse these configured values for this installation:\n```json\n{}\n```",
            serde_json::to_string_pretty(&ordered).map_err(|e| error("setup", e))?
        );
        manifest.instructions.push_str(&context);
        for worker in &mut manifest.agents {
            worker.instructions.push_str(&context);
        }
        Self::new(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_package::Format;

    fn template() -> AgentPackage {
        AgentPackage::parse(&json!({
            "name":"maintenance", "instructions":"Use the adoption configuration.",
            "capabilities":[{"ref":"github","config":{"allow_merge":false}}],
            "triggers":{"work":{"type":"schedule","config":{"message":"Check {{agent.name}}"}}},
            "setup":{"version":1,"inputs":{"type":"object","required":["owner"],"properties":{
                "owner":{"type":"string","minLength":1},"merge":{"type":"boolean","default":false}
            }},"bindings":[{"input":"merge","path":"/capabilities/0/config/allow_merge"}]}
        }).to_string(), Format::Json).unwrap()
    }

    #[test]
    fn setup_round_trips_and_compiles_without_mutating_the_template() {
        let source = template();
        let zipped = AgentPackage::from_zip(&source.to_zip().unwrap()).unwrap();
        assert!(source.diff(&zipped).unwrap().is_empty());
        for format in [Format::Json, Format::Toml, Format::Yaml, Format::Markdown] {
            let restored = AgentPackage::parse(&source.to_string(format).unwrap(), format).unwrap();
            assert!(restored.manifest.setup.is_some());
        }
        let configured = source
            .configure(&json!({"owner":"U123", "merge":true}))
            .unwrap();
        assert!(configured.manifest.setup.is_none());
        assert!(configured.manifest.instructions.contains("U123"));
        assert_eq!(
            configured.manifest.capabilities[0].config_value()["allow_merge"],
            true
        );
        assert_eq!(
            configured.manifest.triggers["work"].config["message"],
            "Check {{agent.name}}"
        );
        assert!(source.manifest.setup.is_some());
        assert!(!source.manifest.instructions.contains("U123"));
    }

    #[test]
    fn rejects_missing_unknown_and_wrongly_typed_answers_without_echoing_values() {
        let source = template();
        for answers in [
            json!({}),
            json!({"owner":"U123","unexpected":true}),
            json!({"owner":"U123","merge":"secret-value"}),
        ] {
            let error = source.configure(&answers).unwrap_err().to_string();
            assert!(!error.contains("secret-value"));
        }
    }

    #[test]
    fn rejects_remote_references_and_host_binding_destinations() {
        let mut setup = template().manifest.setup.unwrap();
        setup.inputs["properties"]["owner"]["$ref"] = json!("https://example.com/schema");
        assert!(setup.validate().is_err());
        let mut setup = template().manifest.setup.unwrap();
        setup.inputs["$schema"] = json!("https://example.com/meta-schema");
        assert!(setup.validate().is_err());
        for path in [
            "/mcpServers/server/headers/Authorization",
            "/channels/slack/config/token",
            "/setup",
            "/triggers/work/enabled",
            "/capabilities/0/config/token",
            "/capabilities/0/config/private_key",
        ] {
            let mut setup = template().manifest.setup.unwrap();
            setup.bindings[0].path = path.into();
            assert!(setup.validate().is_err());
        }
        for name in ["apiKey", "private_key", "credentials"] {
            let mut setup = template().manifest.setup.unwrap();
            setup.inputs["properties"][name] = json!({"type":"string"});
            assert!(setup.validate().is_err());
        }
    }

    #[test]
    fn rejects_small_schemas_that_expand_into_huge_forms() {
        for input in [
            json!({"type":"array","minItems":1000000000,"items":{"type":"string"}}),
            json!({"type":"array","minItems":1000000000}),
            json!({"type":"array","minItems":64,"items":{"type":"array","minItems":64,"items":{"type":"string"}}}),
        ] {
            let mut setup = template().manifest.setup.unwrap();
            setup.inputs["properties"]["owner"] = input;
            assert!(setup.validate().is_err());
        }
    }
}
