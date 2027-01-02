// Feature-oriented domain modules.
//
// Each domain owns its commands (user-facing operations), queries (shared
// read/write helpers), and types. See knowledge/foundations/domains.md for the full pattern.

pub mod common;

pub mod actors;
pub mod agent_channels;
pub mod agent_definitions;
pub mod agent_scripts;
pub mod agent_triggers;
pub mod agents;
pub mod applications;
pub mod audit_logs;
pub mod budgets;
pub mod capabilities;
pub mod change_history;
mod code_execution;
pub mod connected_clients;
pub mod credentials;
pub mod data_plane;
pub mod dreaming;
pub mod evals;
pub mod events;
pub mod external_agents;
pub mod git_fetch;
pub mod git_sources;
pub mod harnesses;
pub mod health_issues;
pub mod images;
pub mod knowledge;
pub mod knowledge_bases;
pub mod knowledge_indexes;
pub mod mcp_servers;
pub mod memory;
pub mod messages;
pub mod model_presets;
pub mod models;
pub mod notifications;
pub mod observers;
pub mod org_ai_clients;
pub mod org_identity_providers;
pub mod org_resolver;
pub mod organizations;
pub mod permissions;
pub mod plugins;
pub mod poppy_agent;
pub mod providers;
pub mod resource_access;
pub mod roles;
pub mod rooms;
pub mod sandbox_templates;
pub mod sandboxes;
pub mod schedules;
pub mod session_commands;
pub mod session_cost;
pub mod session_databases;
pub mod session_files;
pub mod session_git;
pub mod session_resources;
pub mod session_sandbox;
pub mod session_schedules;
pub mod session_storage;
pub mod session_tasks;
pub mod session_trace;
pub mod sessions;
pub mod skills;
pub mod system;
pub mod tool_results;
pub mod usage;
pub mod user_connections;
pub mod users;
pub mod validation;
pub mod workspaces;

pub mod trace_exports;
