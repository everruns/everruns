//! What applies to each permission, from the agent and its organization.

use super::{MAX_PERMISSION_NAME_LEN, PermissionScope, ToolPermission};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Most settings one layer may hold.
pub const MAX_SETTINGS: usize = 200;

/// What happens when the agent wants to use a permission, least careful first.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    /// Runs without asking.
    Allow,
    /// A reviewer model decides, and asks a person when unsure.
    Auto,
    /// A person decides.
    #[default]
    Ask,
    /// Refused; nobody can allow it from chat.
    Never,
}

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Auto => "auto",
            Self::Ask => "ask",
            Self::Never => "never",
        }
    }
}

/// A setting: a mode, and optionally the longest a person may allow it for.
/// Written as `"ask"` or `{ "mode": "ask", "up_to": "once" }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(from = "SettingWire", into = "SettingWire")]
pub struct PermissionSetting {
    pub mode: PermissionMode,
    pub up_to: Option<PermissionScope>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum SettingWire {
    Mode(PermissionMode),
    Limited(Limited),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Limited {
    mode: PermissionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    up_to: Option<PermissionScope>,
}

impl From<SettingWire> for PermissionSetting {
    fn from(wire: SettingWire) -> Self {
        match wire {
            SettingWire::Mode(mode) => Self { mode, up_to: None },
            SettingWire::Limited(Limited { mode, up_to }) => Self { mode, up_to },
        }
    }
}

impl From<PermissionSetting> for SettingWire {
    fn from(setting: PermissionSetting) -> Self {
        match setting.up_to {
            None => Self::Mode(setting.mode),
            up_to => Self::Limited(Limited {
                mode: setting.mode,
                up_to,
            }),
        }
    }
}

impl From<PermissionMode> for PermissionSetting {
    fn from(mode: PermissionMode) -> Self {
        Self { mode, up_to: None }
    }
}

impl PermissionSetting {
    /// The more careful of two settings, field by field.
    fn stricter(self, other: Self) -> Self {
        Self {
            mode: self.mode.max(other.mode),
            up_to: match (self.up_to, other.up_to) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
        }
    }
}

/// Settings by permission name, group name, or pattern ending in `.*`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(transparent)]
pub struct PermissionSettings(pub BTreeMap<String, PermissionSetting>);

/// What applies to one call after every layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveSetting {
    pub mode: PermissionMode,
    /// Longest a person may allow it for.
    pub longest: PermissionScope,
}

impl PermissionSettings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn set(mut self, name: impl Into<String>, setting: impl Into<PermissionSetting>) -> Self {
        self.0.insert(name.into(), setting.into());
        self
    }

    pub fn allow(self, name: impl Into<String>) -> Self {
        self.set(name, PermissionMode::Allow)
    }

    pub fn auto(self, name: impl Into<String>) -> Self {
        self.set(name, PermissionMode::Auto)
    }

    pub fn ask(self, name: impl Into<String>) -> Self {
        self.set(name, PermissionMode::Ask)
    }

    /// Ask, and never let a person allow it for longer than `up_to`.
    pub fn ask_up_to(self, name: impl Into<String>, up_to: PermissionScope) -> Self {
        self.set(
            name,
            PermissionSetting {
                mode: PermissionMode::Ask,
                up_to: Some(up_to),
            },
        )
    }

    pub fn never(self, name: impl Into<String>) -> Self {
        self.set(name, PermissionMode::Never)
    }

    /// Check names and size.
    pub fn validate(&self) -> Result<(), String> {
        if self.0.len() > MAX_SETTINGS {
            return Err(format!("at most {MAX_SETTINGS} permission settings"));
        }
        for name in self.0.keys() {
            validate_name(name.strip_suffix(".*").unwrap_or(name))
                .map_err(|error| format!("permission '{name}' {error}"))?;
        }
        Ok(())
    }

    /// The setting for `name`: its own, else the most careful of its groups',
    /// else the longest matching pattern's.
    pub fn lookup<'a>(
        &self,
        name: &str,
        groups: impl IntoIterator<Item = &'a str>,
    ) -> Option<PermissionSetting> {
        if let Some(exact) = self.0.get(name) {
            return Some(*exact);
        }
        if let Some(grouped) = groups
            .into_iter()
            .filter_map(|group| self.0.get(group).copied())
            .reduce(PermissionSetting::stricter)
        {
            return Some(grouped);
        }
        self.0
            .iter()
            .filter(|(pattern, _)| pattern_matches(pattern, name))
            .max_by_key(|(pattern, _)| pattern.len())
            .map(|(_, setting)| *setting)
    }

    fn for_permission(&self, permission: &ToolPermission) -> Option<PermissionSetting> {
        self.lookup(
            &permission.name,
            permission.groups.iter().map(|group| group.name.as_str()),
        )
    }

    /// What applies to `permission` under these agent settings and the
    /// organization's, which can only add caution.
    pub fn effective(&self, org: &Self, permission: &ToolPermission) -> EffectiveSetting {
        let mut setting = self
            .for_permission(permission)
            .unwrap_or(permission.default.into());
        if let Some(org) = org.for_permission(permission) {
            setting = setting.stricter(org);
        }
        if permission.every_call {
            setting = setting.stricter(PermissionSetting {
                mode: PermissionMode::Ask,
                up_to: Some(PermissionScope::Once),
            });
        }
        EffectiveSetting {
            mode: setting.mode,
            longest: setting
                .up_to
                .map_or(permission.longest, |up_to| up_to.min(permission.longest)),
        }
    }
}

/// Settings that ask about every permission, for when the real ones cannot be
/// read. A bare `*` is not something a config may say, so it cannot be mistaken
/// for a person's choice.
pub fn ask_for_everything() -> PermissionSettings {
    PermissionSettings::new().ask("*")
}

/// `github.*` matches `github.pull_request.merge`, not `github` or `githubx`.
pub fn pattern_matches(pattern: &str, name: &str) -> bool {
    pattern == name
        || pattern == "*"
        || pattern.strip_suffix(".*").is_some_and(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|r| r.starts_with('.'))
        })
}

/// Dotted segments of letters, digits, `_`, `-`.
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > MAX_PERMISSION_NAME_LEN {
        return Err(format!("must be 1 to {MAX_PERMISSION_NAME_LEN} characters"));
    }
    if name.split('.').any(|part| {
        part.is_empty()
            || !part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    }) {
        return Err(
            "must be dotted words of letters, digits, `_` and `-`, optionally ending in `.*`"
                .into(),
        );
    }
    Ok(())
}
