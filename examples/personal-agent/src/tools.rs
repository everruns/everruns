//! The tools the agent changes its own setup with.
//!
//! Each addition names a permission, so the call is held until the person
//! allows it. Removing something takes nothing they did not already have.

use std::path::Path;
use std::sync::Arc;

use everruns::FunctionTool;
use everruns::permissions::{PermissionScope, ToolPermission};
use serde_json::{Value, json};

use crate::setup::{Person, Schedule, Server, folder_names};

/// The plugins you allow people to add: the folders in `plugins`.
pub fn plugin_names(plugins: &Path) -> Vec<String> {
    folder_names(plugins)
}

pub fn setup_tools(person: &Arc<Person>, plugins: &Path) -> Vec<FunctionTool> {
    let allowed = plugin_names(plugins);
    let mut tools = vec![
        FunctionTool::new(
            "add_instruction",
            "Add a lasting instruction for how you work for this person.",
            json!({
                "type": "object",
                "properties": {"instruction": {"type": "string"}},
                "required": ["instruction"]
            }),
            with(person, add_instruction),
        )
        .permission(ask("setup.instruction", "Work differently for you").field("Rule", "instruction")),
        FunctionTool::new(
            "add_mcp_server",
            "Connect a remote MCP server for this person. Its tools are there from their next message.",
            json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "Short lowercase name, such as deepwiki"},
                    "url": {"type": "string", "description": "https address of the MCP endpoint"}
                },
                "required": ["name", "url"]
            }),
            with(person, add_mcp_server),
        )
        .permission(ask("setup.mcp_server", "Connect an MCP server for you").target("address", "{url}")),
        FunctionTool::new(
            "add_schedule",
            "Do a task for this person at a set time, every day or on weekdays.",
            json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "Short lowercase name"},
                    "task": {"type": "string", "description": "What to do each time, complete on its own"},
                    "time": {"type": "string", "description": "Local 24-hour time, such as 08:00"},
                    "days": {"type": "string", "enum": ["every_day", "weekdays"]},
                    "timezone": {"type": "string", "description": "IANA name, such as America/Chicago"}
                },
                "required": ["name", "task", "time", "days", "timezone"]
            }),
            with(person, add_schedule),
        )
        .permission(
            ask("setup.schedule", "Do something for you on a schedule")
                .field("Task", "task")
                .field("Time", "time")
                .field("Days", "days")
                .field("Time zone", "timezone"),
        ),
        FunctionTool::new(
            "save_skill",
            "Save how to do a job as a skill of this person's, for every later chat. The same name replaces the skill they have.",
            json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "Lowercase letters, digits and hyphens"},
                    "description": {"type": "string", "description": "What it does and when to use it, in one line"},
                    "instructions": {"type": "string", "description": "The steps in Markdown, complete on their own"}
                },
                "required": ["name", "description", "instructions"]
            }),
            with(person, save_skill),
        )
        .permission(
            ask("setup.skill", "Save a skill for you")
                .target("skill", "{name}")
                .field("Use it for", "description")
                .field("What it says", "instructions"),
        ),
        FunctionTool::new(
            "show_setup",
            "Read what this person has added: instructions, MCP servers, schedules, skills and plugins.",
            json!({"type": "object", "properties": {}}),
            with(person, |person, _| {
                let mut setup = json!(person.setup());
                setup["skills"] = json!(person.skill_names());
                Ok(setup)
            }),
        ),
        FunctionTool::new(
            "remove_from_setup",
            "Remove an MCP server, schedule, skill or plugin by name, or an instruction by its exact text.",
            json!({
                "type": "object",
                "properties": {"item": {"type": "string"}},
                "required": ["item"]
            }),
            with(person, remove),
        ),
    ];
    if !allowed.is_empty() {
        let schema = json!({
            "type": "object",
            "properties": {"name": {"type": "string", "enum": &allowed}},
            "required": ["name"]
        });
        tools.push(
            FunctionTool::new(
                "add_plugin",
                "Add one of the allowed plugins for this person: skills and tools in one bundle. Their chat starts over with it on their next message.",
                schema,
                with(person, move |person, arguments| add_plugin(person, &allowed, arguments)),
            )
            .permission(ask("setup.plugin", "Add a plugin for you").target("plugin", "{name}")),
        );
    }
    tools
}

/// Asked every time: a yes to one server is not a yes to the next.
fn ask(name: &str, title: &str) -> ToolPermission {
    ToolPermission::new(name)
        .title(title)
        .longest(PermissionScope::Once)
}

fn with(
    person: &Arc<Person>,
    run: impl Fn(&Person, Value) -> Result<Value, String> + Send + Sync + 'static,
) -> impl Fn(Value) -> std::future::Ready<Result<Value, String>> + Send + Sync + 'static {
    let person = person.clone();
    move |arguments| std::future::ready(run(&person, arguments))
}

fn add_instruction(person: &Person, arguments: Value) -> Result<Value, String> {
    let instruction = arguments["instruction"].as_str().unwrap_or_default().trim();
    if instruction.is_empty() {
        return Err("the instruction is empty".into());
    }
    person.change(|setup| {
        if !setup.instructions.iter().any(|known| known == instruction) {
            setup.instructions.push(instruction.to_owned());
        }
        Ok(json!({"added": instruction, "applies": "from now on"}))
    })
}

fn add_mcp_server(person: &Person, arguments: Value) -> Result<Value, String> {
    let server: Server = serde_json::from_value(arguments).map_err(|error| error.to_string())?;
    named(&server.name)?;
    if !server.url.starts_with("https://") {
        return Err("the address must start with https://".into());
    }
    person.change(|setup| {
        setup.mcp_servers.retain(|known| known.name != server.name);
        let added = json!({"added": &server.name, "applies": "from the next message"});
        setup.mcp_servers.push(server);
        Ok(added)
    })
}

fn add_schedule(person: &Person, arguments: Value) -> Result<Value, String> {
    let schedule: Schedule =
        serde_json::from_value(arguments).map_err(|error| error.to_string())?;
    named(&schedule.name)?;
    schedule.local_time()?;
    person.change(|setup| {
        setup.schedules.retain(|known| known.name != schedule.name);
        let added = json!({"added": &schedule});
        setup.schedules.push(schedule);
        Ok(added)
    })
}

fn save_skill(person: &Person, arguments: Value) -> Result<Value, String> {
    let text = |key: &str| arguments[key].as_str().unwrap_or_default().trim();
    let (name, instructions) = (text("name"), text("instructions"));
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if name.is_empty() || !name.chars().all(plain) || name.starts_with('-') || name.ends_with('-') {
        return Err("a skill's name is lowercase letters, digits and hyphens".into());
    }
    let description = text("description")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if description.is_empty() || instructions.is_empty() {
        return Err("a skill needs a description and instructions".into());
    }
    // A JSON string is a YAML string too.
    let skill = format!(
        "---\nname: {name}\ndescription: {}\n---\n\n{instructions}\n",
        json!(description)
    );
    person
        .save_skill(name, &skill)
        .map_err(|error| format!("could not save the skill: {error}"))?;
    Ok(json!({"saved": name, "applies": "from now on"}))
}

fn add_plugin(person: &Person, allowed: &[String], arguments: Value) -> Result<Value, String> {
    let name = arguments["name"].as_str().unwrap_or_default();
    if !allowed.iter().any(|known| known == name) {
        return Err(format!(
            "the plugins to choose from are: {}",
            allowed.join(", ")
        ));
    }
    person.change(|setup| {
        if !setup.plugins.iter().any(|known| known == name) {
            setup.plugins.push(name.to_owned());
        }
        Ok(json!({"added": name, "applies": "from the next message, in a new chat"}))
    })
}

fn remove(person: &Person, arguments: Value) -> Result<Value, String> {
    let item = arguments["item"].as_str().unwrap_or_default();
    if person.skill_names().iter().any(|known| known == item) {
        person
            .remove_skill(item)
            .map_err(|error| format!("could not remove the skill: {error}"))?;
        return Ok(json!({"removed": item}));
    }
    person.change(|setup| {
        let before = setup.clone();
        setup.instructions.retain(|known| known != item);
        setup.mcp_servers.retain(|known| known.name != item);
        setup.schedules.retain(|known| known.name != item);
        setup.plugins.retain(|known| known != item);
        if *setup == before {
            return Err(format!("nothing in the setup is called {item:?}"));
        }
        Ok(json!({"removed": item}))
    })
}

fn named(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    valid
        .then_some(())
        .ok_or_else(|| "a name is lowercase letters, digits and underscores".into())
}
