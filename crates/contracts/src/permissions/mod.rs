//! Permissions: what an agent may do, what it must ask a person for, and what
//! people have already allowed.
//!
//! See the [permissions capability](https://everruns.com/docs/capabilities/permissions/).
//!
//! Decisions:
//!
//! - **One schema on every surface.** A capability declares a
//!   [`ToolPermission`], a person answers a [`PermissionRequest`], and what
//!   they allowed is a [`PermissionGrant`]. The console, Slack, the agent API,
//!   agentd and the framework carry the same three records.
//! - **The platform writes the request.** Its facts come from the declaration
//!   and the call; the agent contributes `reason`, which is plain text.
//! - **A yes never edits configuration.** Grants are their own revocable
//!   records, checked again on every call, so revoking one counts from the
//!   next call.
//! - **Settings only name permissions.** Exact names beat groups, groups beat
//!   patterns, and an organization's setting can only add caution.

mod settings;
mod wire;

#[cfg(test)]
mod tests;

pub use settings::{
    EffectiveSetting, PermissionMode, PermissionSetting, PermissionSettings, ask_for_everything,
    pattern_matches, validate_name,
};
pub use wire::{
    AuthorizePermission, PermissionApprovers, PermissionGrant, PermissionOption, PermissionRequest,
    PermissionsAnswer, PermissionsQuery, PermissionsRequest,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The capability that enforces permissions.
pub const PERMISSIONS_CAPABILITY_ID: &str = "permissions";
/// The tool an agent calls to ask for a permission before it needs it.
pub const REQUEST_PERMISSION_TOOL: &str = "request_permission";
/// Prefix of the permission of a tool that declares none.
pub const TOOL_PERMISSION_PREFIX: &str = "tool.";
/// Prefix of the permission of an MCP server's tool: `mcp.<server>.<tool>`.
pub const MCP_PERMISSION_PREFIX: &str = "mcp.";
/// MCP `_meta` key of a tool that must be confirmed by a person on every call.
pub const MCP_REQUIRES_USER_INTERACTION: &str = "anthropic/requiresUserInteraction";
/// MCP `_meta` key carrying a controller-owned server's [`ToolPermission`].
pub const MCP_PERMISSION_META_KEY: &str = "io.everruns/permission";

/// Longest permission or group name.
pub const MAX_PERMISSION_NAME_LEN: usize = 128;
/// Longest reason an agent may give, in characters.
pub const MAX_REASON_CHARS: usize = 500;
/// Longest note a person may send with a no, in characters.
pub const MAX_NOTE_CHARS: usize = 1_000;
/// How long a permission request stays open: long enough for an unattended
/// run to be answered after a weekend.
pub const PERMISSION_REQUEST_SECONDS: u64 = 7 * 24 * 60 * 60;
/// How the message that carries a person's answer opens. The refused call
/// promises the model a message with these words; without them a model can
/// take the yes for small talk and say that it is still waiting.
pub const PERMISSION_ANSWER_OPENS: &str = "My answer to the permission request:";
/// Longest target id kept on a request or a grant, in characters.
pub const MAX_TARGET_CHARS: usize = 300;

/// How long a yes lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PermissionScope {
    /// This exact call, one time.
    Once,
    /// The rest of this chat, for the person it was given for.
    Chat,
    /// Until someone revokes it.
    Always,
}

impl PermissionScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Chat => "chat",
            Self::Always => "always",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "once" => Some(Self::Once),
            "chat" => Some(Self::Chat),
            "always" => Some(Self::Always),
            _ => None,
        }
    }

    /// Every scope up to and including this one, shortest first.
    pub fn up_to(self) -> Vec<Self> {
        [Self::Once, Self::Chat, Self::Always]
            .into_iter()
            .filter(|scope| *scope <= self)
            .collect()
    }
}

/// Whose account an action uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PermissionAccount {
    /// The agent's own account or settings.
    #[default]
    Agent,
    /// The account or settings of the person talking to the agent. Only that
    /// person can answer.
    Person,
}

/// What an action is done to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionTarget {
    /// Kind of thing (`github_repository`, `mcp_server`).
    #[serde(rename = "type")]
    pub kind: String,
    /// Its name, as people know it.
    #[cfg_attr(feature = "openapi", schema(example = "acme/billing"))]
    pub id: String,
}

impl PermissionTarget {
    pub fn new(kind: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            id: id.into(),
        }
    }
}

/// How a call's arguments name its target. Data rather than a function, so it
/// travels with the tool's definition to wherever the call is checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionTargetSpec {
    /// Kind of thing the target is.
    #[serde(rename = "type")]
    pub kind: String,
    /// Text with `{argument}` placeholders, such as `{owner}/{repo}`.
    #[cfg_attr(feature = "openapi", schema(example = "{repo}"))]
    pub template: String,
    /// Compare without case, for names that ignore it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(example = true))]
    pub ignore_case: bool,
}

impl PermissionTargetSpec {
    /// The target a call names; `None` when an argument is missing, so a grant
    /// for a named target never covers a call that names none.
    pub fn resolve(&self, arguments: &Value) -> Option<PermissionTarget> {
        let id = render(&self.template, arguments)?;
        let id = if self.ignore_case {
            id.to_lowercase()
        } else {
            id
        };
        let id: String = id.trim().to_string();
        if id.is_empty() || id.chars().count() > MAX_TARGET_CHARS {
            return None;
        }
        Some(PermissionTarget::new(self.kind.clone(), id))
    }
}

/// Fill `{argument}` placeholders from string and number arguments.
fn render(template: &str, arguments: &Value) -> Option<String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let close = rest[open..].find('}')? + open;
        match arguments.get(&rest[open + 1..close])? {
            Value::String(text) if !text.trim().is_empty() => out.push_str(text.trim()),
            Value::Number(number) => out.push_str(&number.to_string()),
            _ => return None,
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// Several permissions a person may allow together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionGroup {
    /// Name used in settings and grants (`mcp.manage`).
    #[cfg_attr(feature = "openapi", schema(example = "mcp.manage"))]
    pub name: String,
    /// What allowing it means, as the card says it.
    #[cfg_attr(feature = "openapi", schema(example = "Manage my MCP servers"))]
    pub title: String,
    /// Every permission it covers. A grant keeps this list, so an action added
    /// to the group later asks again.
    #[cfg_attr(feature = "openapi", schema(example = json!(["mcp.server.add", "mcp.server.enable"])))]
    pub includes: Vec<String>,
    /// Longest a person may allow the whole group for.
    #[serde(default = "always")]
    pub longest: PermissionScope,
}

fn always() -> PermissionScope {
    PermissionScope::Always
}

impl PermissionGroup {
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            title: name.clone(),
            name,
            includes: Vec::new(),
            longest: PermissionScope::Always,
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn includes<S: Into<String>>(mut self, names: impl IntoIterator<Item = S>) -> Self {
        self.includes = names.into_iter().map(Into::into).collect();
        self
    }

    pub fn longest(mut self, scope: PermissionScope) -> Self {
        self.longest = scope;
        self
    }
}

/// An argument shown on the card by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionField {
    /// How the card names it.
    #[cfg_attr(feature = "openapi", schema(example = "Pull request"))]
    pub label: String,
    /// Argument the value comes from.
    #[cfg_attr(feature = "openapi", schema(example = "number"))]
    pub argument: String,
}

/// The permission a tool's calls need, declared by the capability in code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ToolPermission {
    /// Dotted name (`github.pull_request.merge`).
    #[cfg_attr(feature = "openapi", schema(example = "github.pull_request.merge"))]
    pub name: String,
    /// What the agent wants to do, as the card says it ("Merge pull requests").
    #[cfg_attr(feature = "openapi", schema(example = "Merge pull requests"))]
    pub title: String,
    /// What a call acts on, read from its arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PermissionTargetSpec>,
    /// Longest a person may allow it for.
    #[serde(default = "always")]
    pub longest: PermissionScope,
    /// What applies when no setting names this permission. A capability sets
    /// it from its own config, so its old switches keep their meaning.
    #[serde(default)]
    pub default: PermissionMode,
    /// Whose account the tool uses.
    #[serde(default)]
    pub acts_as: PermissionAccount,
    /// A person confirms every call, whatever is allowed: no reviewer and no
    /// longer yes stands in. `never` still refuses.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "openapi", schema(example = false))]
    pub every_call: bool,
    /// What the person should expect after a yes, such as `sign_in`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "sign_in"))]
    pub then: Option<String>,
    /// Groups a person may allow it with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<PermissionGroup>,
    /// Arguments the card names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<PermissionField>,
    /// Permissions that apply instead when a call carries an argument, in
    /// order: adding a server by address needs more than adding a listed one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cases: Vec<PermissionCase>,
}

/// A permission that applies when a call carries `argument`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PermissionCase {
    /// The argument that makes this case apply.
    #[cfg_attr(feature = "openapi", schema(example = "url"))]
    pub argument: String,
    /// The argument's value; any value that is not null or empty when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Object>))]
    pub equals: Option<Value>,
    /// What such a call needs.
    #[cfg_attr(feature = "openapi", schema(no_recursion))]
    pub permission: Box<ToolPermission>,
}

impl PermissionCase {
    fn applies(&self, arguments: &Value) -> bool {
        let value = arguments.get(&self.argument).unwrap_or(&Value::Null);
        match &self.equals {
            Some(wanted) => value == wanted,
            None => match value {
                Value::Null => false,
                Value::String(text) => !text.trim().is_empty(),
                _ => true,
            },
        }
    }
}

impl ToolPermission {
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            title: name.clone(),
            name,
            target: None,
            longest: PermissionScope::Always,
            default: PermissionMode::Ask,
            acts_as: PermissionAccount::Agent,
            every_call: false,
            then: None,
            groups: Vec::new(),
            fields: Vec::new(),
            cases: Vec::new(),
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// Name the target from the call's arguments, as `{argument}` placeholders.
    pub fn target(mut self, kind: impl Into<String>, template: impl Into<String>) -> Self {
        self.target = Some(PermissionTargetSpec {
            kind: kind.into(),
            template: template.into(),
            ignore_case: false,
        });
        self
    }

    /// Compare targets without case.
    pub fn ignore_target_case(mut self) -> Self {
        if let Some(target) = &mut self.target {
            target.ignore_case = true;
        }
        self
    }

    pub fn longest(mut self, scope: PermissionScope) -> Self {
        self.longest = scope;
        self
    }

    /// What applies when no setting names this permission.
    pub fn default_mode(mut self, mode: PermissionMode) -> Self {
        self.default = mode;
        self
    }

    pub fn acts_as(mut self, account: PermissionAccount) -> Self {
        self.acts_as = account;
        self
    }

    /// A person confirms every call.
    pub fn every_call(mut self) -> Self {
        self.every_call = true;
        self
    }

    /// What the person should expect after a yes, such as `sign_in`.
    pub fn then(mut self, next: impl Into<String>) -> Self {
        self.then = Some(next.into());
        self
    }

    pub fn group(mut self, group: PermissionGroup) -> Self {
        self.groups.push(group);
        self
    }

    pub fn field(mut self, label: impl Into<String>, argument: impl Into<String>) -> Self {
        self.fields.push(PermissionField {
            label: label.into(),
            argument: argument.into(),
        });
        self
    }

    /// Use `permission` instead when a call carries `argument`.
    pub fn when(mut self, argument: impl Into<String>, permission: ToolPermission) -> Self {
        self.cases.push(PermissionCase {
            argument: argument.into(),
            equals: None,
            permission: Box::new(permission),
        });
        self
    }

    /// Use `permission` instead when `argument` has this value.
    pub fn when_equals(
        mut self,
        argument: impl Into<String>,
        value: impl Into<Value>,
        permission: ToolPermission,
    ) -> Self {
        self.cases.push(PermissionCase {
            argument: argument.into(),
            equals: Some(value.into()),
            permission: Box::new(permission),
        });
        self
    }

    /// The permission this exact call needs.
    pub fn for_call(&self, arguments: &Value) -> &ToolPermission {
        self.cases
            .iter()
            .find(|case| case.applies(arguments))
            .map_or(self, |case| case.permission.for_call(arguments))
    }

    /// This permission and those of its cases.
    pub fn all(&self) -> Vec<&ToolPermission> {
        let mut all = vec![self];
        for case in &self.cases {
            all.extend(case.permission.all());
        }
        all
    }

    /// The target `arguments` name.
    pub fn target_of(&self, arguments: &Value) -> Option<PermissionTarget> {
        self.target.as_ref()?.resolve(arguments)
    }
}

/// Every permission the tools offered in a turn declare. The act step puts it
/// on the tool context, so asking for a permission ahead of time finds it
/// whichever server or capability the tool comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionCatalog(pub Vec<ToolPermission>);

impl PermissionCatalog {
    pub fn from_definitions(definitions: &[crate::tool_types::ToolDefinition]) -> Self {
        let mut all: Vec<ToolPermission> = Vec::new();
        for definition in definitions {
            let Some(declared) = &definition.hints().permission else {
                continue;
            };
            for permission in declared.all() {
                if !all.iter().any(|known| known.name == permission.name) {
                    all.push(permission.clone());
                }
            }
        }
        Self(all)
    }

    pub fn find(&self, name: &str) -> Option<&ToolPermission> {
        self.0.iter().find(|permission| permission.name == name)
    }
}

/// One block of facts on a request, drawn by each surface in its own way.
///
/// Decision: data, never markup or generated UI. A card that an agent could
/// draw is a card that could lie about what is being allowed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PermissionDetail {
    Fields {
        fields: Vec<DetailField>,
    },
    Text {
        text: String,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        items: Vec<String>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Diff {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        diff: String,
    },
    Image {
        url: String,
        alt: String,
    },
    File {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Link {
        url: String,
        label: String,
    },
}

/// A labelled value of a [`PermissionDetail::Fields`] block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DetailField {
    /// What the value is.
    #[cfg_attr(feature = "openapi", schema(example = "Pull request"))]
    pub label: String,
    /// The value, as plain text.
    #[cfg_attr(feature = "openapi", schema(example = "#412 Fix flaky timer test"))]
    pub value: String,
}

/// Budget for a request's details, in serialized bytes.
pub const MAX_DETAILS_BYTES: usize = 16 * 1024;

/// Keep the leading blocks that fit the budget, and only `https` links and
/// images, so a request stays small and never opens anything else.
pub fn bound_details(details: Vec<PermissionDetail>) -> Vec<PermissionDetail> {
    let mut left = MAX_DETAILS_BYTES;
    details
        .into_iter()
        .filter(|detail| match detail {
            PermissionDetail::Link { url, .. } | PermissionDetail::Image { url, .. } => {
                url.starts_with("https://")
            }
            _ => true,
        })
        .take_while(|detail| {
            let size = serde_json::to_string(detail).map_or(usize::MAX, |text| text.len());
            let fits = size <= left;
            left = left.saturating_sub(size);
            fits
        })
        .collect()
}

/// `text` cut to `max` characters.
pub fn clip(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}
