//! The tools the agent changes its own setup with.
//!
//! Each addition names a permission, so the call is held until the person
//! allows it. Removing something takes nothing they did not already have.

use std::sync::Arc;

use everruns::FunctionTool;
use everruns::permissions::{PermissionScope, ToolPermission};
use serde_json::{Value, json};

use crate::setup::{Person, Schedule, Server};

pub fn setup_tools(person: &Arc<Person>) -> Vec<FunctionTool> {
    vec![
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
            "show_setup",
            "Read what this person has added: instructions, MCP servers and schedules.",
            json!({"type": "object", "properties": {}}),
            with(person, |person, _| Ok(json!(person.setup()))),
        ),
        FunctionTool::new(
            "remove_from_setup",
            "Remove an MCP server or schedule by name, or an instruction by its exact text.",
            json!({
                "type": "object",
                "properties": {"item": {"type": "string"}},
                "required": ["item"]
            }),
            with(person, remove),
        ),
    ]
}

/// Asked every time: a yes to one server is not a yes to the next.
fn ask(name: &str, title: &str) -> ToolPermission {
    ToolPermission::new(name)
        .title(title)
        .longest(PermissionScope::Once)
}

fn with(
    person: &Arc<Person>,
    run: fn(&Person, Value) -> Result<Value, String>,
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

fn remove(person: &Person, arguments: Value) -> Result<Value, String> {
    let item = arguments["item"].as_str().unwrap_or_default();
    person.change(|setup| {
        let before = setup.clone();
        setup.instructions.retain(|known| known != item);
        setup.mcp_servers.retain(|known| known.name != item);
        setup.schedules.retain(|known| known.name != item);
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
