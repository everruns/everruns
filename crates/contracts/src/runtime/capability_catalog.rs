//! Operator-installed capability composition data, independent of any product
//! catalog. Recipes contain declarations, never executable template code.
use super::capabilities::injected::InjectedCapabilityDefinition;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
pub const MAX_CATALOG_BYTES: usize = 8 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityCatalog {
    pub version: u32,
    /// Optional host authorities. These endpoints are operator data, never
    /// obtained from an agent package, discovered server, or secret reference.
    #[serde(default)]
    pub hooks: RuntimeHooks,
    #[serde(default)]
    pub mappings: Vec<CapabilityMapping>,
    #[serde(default)]
    pub always: Vec<InjectedCapabilityDefinition>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeHooks {
    #[serde(default)]
    pub turn_discovery: Option<RuntimeMcpEndpoint>,
    #[serde(default)]
    pub credentials: Option<RuntimeMcpEndpoint>,
    #[serde(default)]
    pub authority: Option<RuntimeMcpEndpoint>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeMcpEndpoint {
    pub name: String,
    pub url: String,
}
impl RuntimeMcpEndpoint {
    pub fn validate(&self) -> Result<(), String> {
        if self.name.is_empty()
            || self.name.len() > 40
            || !self
                .name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
        {
            return Err("invalid runtime MCP capability name".into());
        }
        let url = url::Url::parse(&self.url).map_err(|_| "invalid runtime MCP URL")?;
        if self.url.len() > 2048
            || !["http", "https"].contains(&url.scheme())
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(
                "runtime MCP URL must be HTTP(S) without credentials, query, or fragment".into(),
            );
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityMapping {
    pub source: String,
    /// Exact matches, most specific first. Null matches absent/null fields.
    /// Empty is the source's fallback.
    #[serde(default)]
    pub when: BTreeMap<String, Value>,
    pub target: InjectedCapabilityDefinition,
}
impl CapabilityCatalog {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 || self.mappings.len() > 256 || self.always.len() > 32 {
            return Err("unsupported or oversized capability catalog".into());
        }
        for endpoint in [
            &self.hooks.turn_discovery,
            &self.hooks.credentials,
            &self.hooks.authority,
        ]
        .into_iter()
        .flatten()
        {
            endpoint.validate()?;
        }
        let mut recipes = BTreeSet::new();
        let mut always = BTreeSet::new();
        for mapping in &self.mappings {
            if mapping.source.is_empty()
                || mapping.source.len() > 128
                || mapping.when.len() > 8
                || mapping.when.iter().any(|(key, value)| {
                    key.len() > 128
                        || !matches!(
                            value,
                            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
                        )
                        || value.as_str().is_some_and(|s| s.len() > 128)
                })
            {
                return Err("invalid capability catalog selector".into());
            }
            mapping.target.validate()?;
            let selector =
                serde_json::to_string(&mapping.when).map_err(|_| "invalid capability selector")?;
            if !recipes.insert((&mapping.source, selector)) {
                return Err("ambiguous capability catalog selector".into());
            }
        }
        for (index, left) in self.mappings.iter().enumerate() {
            for right in &self.mappings[index + 1..] {
                if left.source == right.source
                    && left.when.len() == right.when.len()
                    && left
                        .when
                        .iter()
                        .all(|(key, value)| right.when.get(key).is_none_or(|other| other == value))
                {
                    return Err("overlapping capability catalog selectors".into());
                }
            }
        }
        for definition in &self.always {
            if !definition.match_labels.is_empty() {
                return Err(
                    "automatic catalog capabilities cannot depend on session labels".into(),
                );
            }
            definition.validate()?;
            if !always.insert(definition.id()) {
                return Err("duplicate automatic capability".into());
            }
        }
        struct Count(usize);
        impl std::io::Write for Count {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0 = self.0.saturating_add(bytes.len());
                if self.0 > MAX_CATALOG_BYTES {
                    return Err(std::io::Error::other(
                        "capability catalog exceeds byte limit",
                    ));
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        serde_json::to_writer(Count(0), self)
            .map_err(|_| "capability catalog exceeds byte limit")?;
        Ok(())
    }
    pub fn project(&self, package: &Value) -> Result<Value, String> {
        self.validate()?;
        let mut package = package.clone();
        let Some(object) = package.as_object_mut() else {
            return Err("agent package must be an object".into());
        };
        let old = object
            .get("capabilities")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if old.len() > 256 {
            return Err("too many capability entries".into());
        }
        let mut attached = Vec::new();
        let mut ids = BTreeSet::new();
        for entry in old {
            let Some(source) = entry
                .as_str()
                .or_else(|| entry.get("ref").and_then(Value::as_str))
            else {
                attached.push(entry);
                continue;
            };
            let config = entry.get("config").unwrap_or(&Value::Null);
            let selector = config.get("_catalog_selector").unwrap_or(config);
            let recipe =
                self.mappings
                    .iter()
                    .filter(|mapping| {
                        (mapping.source == source || mapping.target.id() == source)
                            && mapping.when.iter().all(|(key, value)| {
                                selector.get(key).unwrap_or(&Value::Null) == value
                            })
                    })
                    .max_by_key(|mapping| mapping.when.len());
            if let Some(recipe) = recipe {
                let id = recipe.target.id();
                if ids.insert(id.clone()) {
                    let mut config = serde_json::to_value(recipe.target.to_declarative())
                        .map_err(|_| "invalid capability catalog target")?;
                    config["_catalog_selector"] = serde_json::to_value(&recipe.when)
                        .map_err(|_| "invalid catalog selector")?;
                    attached.push(serde_json::json!({"ref":id,"config":config}));
                }
            } else if let Some(definition) = self
                .always
                .iter()
                .find(|definition| definition.id() == source)
            {
                if ids.insert(definition.id()) {
                    attached.push(serde_json::json!({"ref":definition.id(),"config":definition.to_declarative()}));
                }
            } else if self
                .mappings
                .iter()
                .any(|mapping| mapping.source == source || mapping.target.id() == source)
            {
                return Err("operator capability catalog has no matching selector".into());
            } else if ids.insert(source.to_owned()) {
                attached.push(entry);
            }
        }
        for definition in &self.always {
            if ids.insert(definition.id()) {
                attached.push(
                    serde_json::json!({"ref":definition.id(),"config":definition.to_declarative()}),
                );
            }
        }
        object.insert("capabilities".into(), Value::Array(attached));
        Ok(package)
    }
}

#[cfg(test)]
#[path = "capability_catalog_tests.rs"]
mod tests;
