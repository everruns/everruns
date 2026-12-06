use super::super::agent_channels::record::work_chat::{
    PublicationAppearance, WorkChatConfig, WorkChatMembership,
};
use crate::domains::common::CommandError;
use chrono::{DateTime, Utc};
use everruns_contracts::typed_id::ApplicationId;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Audience admission and optional workspace features.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplicationConfig {
    /// Presentation across the published workspace, including its embedded Chats.
    #[serde(default)]
    pub appearance: PublicationAppearance,
    /// Publish an API/MCP-only Application without a browser hostname or initial navigation.
    #[serde(default)]
    #[schema(example = false)]
    pub api_only: bool,
    /// Bounded participant collaboration; disabled until explicitly configured.
    #[serde(default)]
    pub collaboration: CollaborationPolicy,
    /// Who may sign in: organization members by default, invited people, or anyone.
    #[serde(default = "default_membership")]
    pub membership: WorkChatMembership,
    /// Verified email addresses admitted when membership is invites.
    #[serde(default)]
    pub invites: Vec<String>,
    /// Show a launcher for published Applications in the organization sidebar.
    #[serde(default)]
    pub show_in_sidebar: bool,
    /// Reserved until the automation runtime is available. Enabling is rejected.
    #[serde(default)]
    pub automations: bool,
}
fn default_membership() -> WorkChatMembership {
    WorkChatMembership::OrgUsers
}
impl Default for ApplicationConfig {
    fn default() -> Self {
        Self {
            appearance: PublicationAppearance::default(),
            api_only: false,
            collaboration: CollaborationPolicy::default(),
            membership: default_membership(),
            invites: Vec::new(),
            show_in_sidebar: false,
            automations: false,
        }
    }
}
impl ApplicationConfig {
    #[allow(clippy::field_reassign_with_default)] // WorkChatConfig has private legacy fields.
    pub fn audience(&self) -> WorkChatConfig {
        let mut config = WorkChatConfig::default();
        config.membership = self.membership;
        config.invites = self.invites.clone();
        config
    }
    pub fn prepare(&mut self) -> Result<(), CommandError> {
        self.collaboration.validate()?;
        if self.automations {
            return Err(CommandError::bad_request(
                "Automations are not available yet",
            ));
        }
        if self.invites.len() > 50 {
            return Err(CommandError::bad_request(
                "At most 50 invited email addresses are supported",
            ));
        }
        self.invites = self
            .invites
            .iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        self.invites.sort();
        self.invites.dedup();
        if self
            .invites
            .iter()
            .any(|s| s.len() > 254 || !s.contains('@') || s.chars().any(char::is_whitespace))
        {
            return Err(CommandError::bad_request("Invites must be email addresses"));
        }
        if self.membership != WorkChatMembership::Invites {
            self.invites.clear();
        }
        Ok(())
    }
}

/// Publisher-owned limits, independent of the runtime room collection.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
/// Publisher controls bounding participant collaboration.
pub struct CollaborationPolicy {
    /// Allow explicitly enrolled external agents to access rooms.
    #[schema(example = false)]
    pub external_agents: bool,
    /// Allow participants with creation authority to create rooms.
    #[schema(example = false)]
    pub allow_room_creation: bool,
    /// Allow authorized creators to invite existing participants.
    #[schema(example = false)]
    pub allow_participant_invites: bool,
    /// Maximum unarchived rooms within this Application.
    #[schema(example = 100)]
    pub max_active_rooms: i64,
    /// Maximum unarchived rooms created by one participant.
    #[schema(example = 20)]
    pub max_rooms_per_participant: i64,
    /// Hourly posting limit for each participant.
    #[schema(example = 200)]
    pub max_posts_per_hour: i64,
    /// Room templates available to authorized creators.
    pub templates: Vec<RoomTemplate>,
}
impl Default for CollaborationPolicy {
    fn default() -> Self {
        Self {
            external_agents: false,
            allow_room_creation: false,
            allow_participant_invites: false,
            max_active_rooms: 100,
            max_rooms_per_participant: 20,
            max_posts_per_hour: 200,
            templates: vec![RoomTemplate::default()],
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(default, deny_unknown_fields)]
/// Visibility, hosted agents and loop limits available for room creation.
pub struct RoomTemplate {
    /// Stable publisher-defined template name.
    #[schema(example = "conversation")]
    pub name: String,
    /// Agent IDs that a creator may attach. Resolved in the Application's org.
    pub agents: Vec<String>,
    /// Permit rooms visible to the whole current Application audience.
    #[schema(example = false)]
    pub allow_application_visibility: bool,
    /// Bound automated reply chains and hosted agent wakes.
    pub loop_limits: crate::domains::rooms::rules::LoopLimits,
}
impl Default for RoomTemplate {
    fn default() -> Self {
        Self {
            name: "conversation".into(),
            agents: vec![],
            allow_application_visibility: false,
            loop_limits: Default::default(),
        }
    }
}
impl CollaborationPolicy {
    fn validate(&self) -> Result<(), CommandError> {
        let mut names = std::collections::HashSet::new();
        if !(1..=1000).contains(&self.max_active_rooms)
            || !(1..=100).contains(&self.max_rooms_per_participant)
            || !(1..=1000).contains(&self.max_posts_per_hour)
            || self.templates.len() > 20
            || self
                .templates
                .iter()
                .any(|t| !valid_slug(&t.name) || !names.insert(&t.name) || t.agents.len() > 20)
        {
            return Err(CommandError::bad_request(
                "Invalid collaboration limits or templates",
            ));
        }
        Ok(())
    }
}

/// Existing runtime resource exposed through the Application.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationResourceKind {
    Chat,
    Room,
    Memory,
}
/// One named navigation entry and its explicitly shared resource.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplicationResource {
    /// Unique navigation path within the Application.
    #[schema(example = "incident-review")]
    pub slug: String,
    /// Display label shown to participants.
    #[schema(example = "Incident reviewer")]
    pub name: String,
    /// The existing resource type exposed by this navigation entry.
    pub kind: ApplicationResourceKind,
    /// Public ID of a Chat channel, Room, or organization Memory.
    pub resource_id: String,
    /// Allow Memory writes; false for read-only Memory and all other resource kinds.
    #[serde(default)]
    pub writable: bool,
}
/// Author-editable Application presentation, audience and resource bindings.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplicationInput {
    /// Display name, between 1 and 120 characters after trimming.
    #[schema(example = "Incident reviewer")]
    pub name: String,
    /// Immutable URL slug, unique within the organization, independent of the generated address.
    #[schema(example = "incident-review")]
    pub slug: String,
    /// Overview text for participants, up to 2000 characters.
    #[serde(default)]
    pub description: String,
    /// Audience and optional sidebar configuration.
    #[serde(default)]
    pub config: ApplicationConfig,
    /// Ordered resource bindings; at most 50, with unique paths and IDs.
    #[serde(default)]
    pub resources: Vec<ApplicationResource>,
}
impl ApplicationInput {
    pub fn prepare(&mut self) -> Result<(), CommandError> {
        self.name = self.name.trim().to_owned();
        if self.name.is_empty()
            || self.name.chars().count() > 120
            || self.description.chars().count() > 2000
        {
            return Err(CommandError::bad_request(
                "A name of 1–120 characters and description of at most 2000 characters are required",
            ));
        }
        if !valid_slug(&self.slug) {
            return Err(CommandError::bad_request(
                "Choose a URL slug of 3–48 lowercase letters, digits or hyphens, starting with a letter",
            ));
        }
        self.config.prepare()?;
        if self.resources.len() > 50 {
            return Err(CommandError::bad_request(
                "At most 50 resources are supported",
            ));
        }
        let mut slugs = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        for r in &mut self.resources {
            r.name = r.name.trim().to_owned();
            if !valid_slug(&r.slug)
                || !slugs.insert(r.slug.clone())
                || !ids.insert(r.resource_id.clone())
                || r.name.is_empty()
                || r.name.chars().count() > 120
                || (r.writable && r.kind != ApplicationResourceKind::Memory)
            {
                return Err(CommandError::bad_request(
                    "Resources need unique names and IDs, valid slugs and explicit memory access",
                ));
            }
        }
        Ok(())
    }
}
pub fn valid_slug(s: &str) -> bool {
    (3..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
/// An organization-owned publication with a permanent name and versioned configuration.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Application {
    /// Stable public Application identifier.
    pub id: ApplicationId,
    /// Display name shown in the editor and published workspace.
    #[schema(example = "Incident reviewer")]
    pub name: String,
    /// Organization-scoped URL slug; the generated public address is separate.
    #[schema(example = "incident-review")]
    pub slug: String,
    /// Participant-facing overview text.
    pub description: String,
    /// Publication state: draft, published, or archived.
    pub status: String,
    /// Current audience and workspace settings.
    pub config: ApplicationConfig,
    /// Ordered navigation entries and explicit shared-resource grants.
    pub resources: Vec<ApplicationResource>,
    /// Optimistic concurrency version required for updates and status changes.
    pub version: i64,
    /// Published hostname, or null when the deployment has no publication domain.
    pub public_url: Option<String>,
    /// Previously assigned addresses retained for existing links.
    pub url_aliases: Vec<String>,
    /// Time the Application and its stable name were created.
    pub created_at: DateTime<Utc>,
    /// Time of the latest configuration or publication change.
    pub updated_at: DateTime<Utc>,
}
pub fn public_url(host_label: &str) -> Option<String> {
    let domain = std::env::var("CHAT_DOMAIN").ok()?;
    if domain.is_empty()
        || domain.contains("..")
        || !domain
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'.' || c == b'-')
    {
        return None;
    }
    Some(format!("https://{host_label}.{domain}"))
}
