//! Agent-authored generative UI (```a2ui blocks) as channel-neutral rich messages.
//!
//! Decisions:
//! - A reply with no `a2ui` fence, or with one that does not parse, is left to the
//!   caller's Markdown path unchanged: rich layout is an upgrade, never a loss.
//! - Both A2UI forms are read: the 1.0 operations the `a2ui` capability teaches
//!   (see `channelkit_ui_v1`) and the older `{type, props, children}` tree.
//!   Components a chat cannot draw (forms) become a short note; unknown
//!   components contribute their children.
//! - An action button posts its message as the clicker. Slack shows the exact
//!   message in a confirmation before sending whenever it differs from the label,
//!   so nobody sends text they did not see. Buttons are only interactive when the
//!   host can bind them to a session; otherwise they stay in the fallback text.
use channelkit::{Align, Ui, UiBlock, UiButton, UiColumn, UiField, UiTable};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Action ids for agent buttons; the host routes clicks with this prefix.
pub const UI_ACTION_PREFIX: &str = "ui:";

/// The value an interactive button carries back to the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiActionBinding {
    /// Session the message was posted for. The host re-checks it org-scoped.
    pub session_id: String,
    /// The message posted as the clicker.
    pub text: String,
}

#[path = "channelkit_ui_v1.rs"]
mod v1;

const FENCE: &str = "```a2ui";
const MAX_FENCES: usize = 8;
const MAX_NODES: usize = 400;
const MAX_DEPTH: usize = 12;

/// Byte offset where the first ```a2ui fence line starts, if any.
pub fn fence_start(text: &str) -> Option<usize> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if line.trim_start().starts_with(FENCE) {
            return Some(offset + (line.len() - line.trim_start().len()));
        }
        offset += line.len();
    }
    None
}

enum Segment<'a> {
    Markdown(&'a str),
    Tree(Value),
    Surface(String),
}

/// Split into Markdown and parsed A2UI trees; `None` if a fence is unclosed or
/// does not parse, so the caller keeps the original text.
fn segments(text: &str) -> Option<(Vec<Segment<'_>>, v1::Surfaces)> {
    let mut out = Vec::new();
    let mut surfaces = v1::Surfaces::default();
    let mut rest = text;
    let mut fences = 0;
    while let Some(start) = fence_start(rest) {
        fences += 1;
        if fences > MAX_FENCES {
            return None;
        }
        out.push(Segment::Markdown(&rest[..start]));
        let body_start = start + rest[start..].find('\n')? + 1;
        let close = rest[body_start..]
            .split_inclusive('\n')
            .scan(body_start, |offset, line| {
                let at = *offset;
                *offset += line.len();
                Some((at, line))
            })
            .find(|(_, line)| line.trim() == "```")?;
        let body = &rest[body_start..close.0];
        match serde_json::from_str::<Value>(body) {
            Ok(tree) if tree.get("type").is_some_and(Value::is_string) => {
                out.push(Segment::Tree(tree));
            }
            _ => out.extend(surfaces.apply(body)?.into_iter().map(Segment::Surface)),
        }
        rest = &rest[close.0 + close.1.len()..];
    }
    if fences == 0 {
        return None;
    }
    out.push(Segment::Markdown(rest));
    Some((out, surfaces))
}

struct Builder<'a> {
    blocks: Vec<UiBlock>,
    session_id: Option<&'a str>,
    nodes: usize,
    buttons: usize,
    neutralize: &'a dyn Fn(&str) -> String,
}

fn str_prop<'v>(node: &'v Value, name: &str) -> Option<&'v str> {
    node.get("props")?
        .get(name)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn numeric(cell: &str) -> bool {
    let trimmed = cell
        .trim()
        .trim_start_matches(['~', '$', '€', '£', '+', '-'])
        .trim_end_matches(['%', 's']);
    !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
}

impl Builder<'_> {
    fn text(&self, text: &str) -> String {
        (self.neutralize)(text)
    }

    /// Buttons join the actions row just above them, as a row of buttons
    /// written one component at a time should read.
    fn push_buttons(&mut self, buttons: Vec<UiButton>) {
        for button in buttons {
            match self.blocks.last_mut() {
                Some(UiBlock::Actions(row)) if row.len() < channelkit::MAX_UI_BUTTONS => {
                    row.push(button)
                }
                _ => self.blocks.push(UiBlock::Actions(vec![button])),
            }
        }
    }

    fn button(&mut self, node: &Value) -> Option<UiButton> {
        let label = str_prop(node, "label")?
            .chars()
            .take(75)
            .collect::<String>();
        let action = node.get("props")?.get("action")?;
        self.buttons += 1;
        let id = format!("{UI_ACTION_PREFIX}{}", self.buttons);
        let primary = str_prop(node, "variant") == Some("primary");
        match action.get("type")?.as_str()? {
            "open_url" => {
                let url = action.get("url")?.as_str()?;
                url.starts_with("https://").then(|| UiButton {
                    id,
                    label,
                    value: None,
                    url: Some(url.to_owned()),
                    primary,
                    confirm: None,
                })
            }
            "message" => {
                let text = self.text(action.get("text")?.as_str()?.trim());
                let session_id = self.session_id?;
                if text.is_empty() {
                    return None;
                }
                let value = serde_json::to_string(&UiActionBinding {
                    session_id: session_id.to_owned(),
                    text: text.clone(),
                })
                .ok()
                .filter(|value| value.len() <= 2000)?;
                let confirm =
                    (text.trim() != label.trim()).then(|| text.chars().take(300).collect());
                // A message longer than the confirmation can show is not sendable.
                if text.chars().count() > 300 {
                    return None;
                }
                Some(UiButton {
                    id,
                    label,
                    value: Some(value),
                    url: None,
                    primary,
                    confirm,
                })
            }
            _ => None,
        }
    }

    fn walk(&mut self, node: &Value, depth: usize) {
        self.nodes += 1;
        if depth > MAX_DEPTH || self.nodes > MAX_NODES {
            return;
        }
        let kind = node.get("type").and_then(Value::as_str).unwrap_or_default();
        let children = node
            .get("children")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        match kind {
            "Heading" => {
                if let Some(text) = str_prop(node, "text") {
                    let level = node["props"]["level"].as_u64().unwrap_or(1);
                    let text = self.text(text);
                    self.blocks.push(if level <= 2 {
                        UiBlock::Heading(text)
                    } else {
                        UiBlock::Text(format!("**{text}**"))
                    });
                }
            }
            "Text" => {
                if let Some(text) = str_prop(node, "text") {
                    let text = self.text(text);
                    self.blocks.push(match str_prop(node, "tone") {
                        Some("muted" | "secondary" | "subtle") => UiBlock::Context(text),
                        _ => UiBlock::Text(text),
                    });
                }
            }
            "Callout" => {
                let emoji = match str_prop(node, "variant") {
                    Some("warning") => "⚠️ ",
                    Some("error" | "danger" | "destructive") => "🔴 ",
                    Some("success") => "✅ ",
                    _ => "",
                };
                let body = str_prop(node, "text").map(|t| self.text(t));
                let title = str_prop(node, "title").map(|t| self.text(t));
                let text = match (title, body) {
                    (Some(title), Some(body)) => format!("{emoji}**{title}**\n{body}"),
                    (Some(only), None) | (None, Some(only)) => format!("{emoji}{only}"),
                    (None, None) => return,
                };
                self.blocks.push(UiBlock::Text(text));
            }
            "Badge" => {
                if let Some(label) = str_prop(node, "label") {
                    let label = self.text(label);
                    self.blocks.push(UiBlock::Context(label));
                }
            }
            "Image" => {
                if let Some(src) = str_prop(node, "src").filter(|s| s.starts_with("https://")) {
                    let alt = str_prop(node, "alt")
                        .or_else(|| str_prop(node, "caption"))
                        .unwrap_or("image");
                    self.blocks.push(UiBlock::Image {
                        url: src.to_owned(),
                        alt: self.text(alt),
                    });
                    if let Some(caption) = str_prop(node, "caption") {
                        let caption = self.text(caption);
                        self.blocks.push(UiBlock::Context(caption));
                    }
                }
            }
            "CodeBlock" => {
                if let Some(code) = node["props"]["code"].as_str() {
                    let language = str_prop(node, "language").unwrap_or_default();
                    let code = code.replace("```", "ˋˋˋ");
                    self.blocks
                        .push(UiBlock::Text(format!("```{language}\n{code}\n```")));
                }
            }
            "Separator" => self.blocks.push(UiBlock::Divider),
            "List" => self.list(node, children),
            "Table" => self.table(node),
            "Button" => {
                if let Some(button) = self.button(node) {
                    self.push_buttons(vec![button]);
                }
            }
            "ButtonGroup" => {
                let buttons = children
                    .iter()
                    .filter_map(|child| self.button(child))
                    .collect();
                self.push_buttons(buttons);
            }
            "Form" | "TextField" | "Textarea" | "Select" | "Checkbox" => {
                if kind == "Form" {
                    self.blocks.push(UiBlock::Context(
                        "This form can be filled in from the Everruns session.".into(),
                    ));
                }
            }
            "Stack"
                if children.iter().all(|c| {
                    matches!(
                        c.get("type").and_then(Value::as_str),
                        Some("Badge" | "Text")
                    )
                }) && matches!(str_prop(node, "direction"), Some("row" | "horizontal")) =>
            {
                let parts = children
                    .iter()
                    .filter_map(|c| str_prop(c, "label").or_else(|| str_prop(c, "text")))
                    .map(|t| self.text(t))
                    .collect::<Vec<_>>();
                if !parts.is_empty() {
                    self.blocks.push(UiBlock::Context(parts.join(" · ")));
                }
            }
            _ => {
                for child in children {
                    self.walk(child, depth + 1);
                }
            }
        }
    }

    fn list(&mut self, node: &Value, children: &[Value]) {
        let items = children
            .iter()
            .filter_map(|item| {
                Some((
                    self.text(str_prop(item, "title")?),
                    str_prop(item, "value").map(|v| self.text(v)),
                    str_prop(item, "description").map(|v| self.text(v)),
                ))
            })
            .collect::<Vec<_>>();
        if items.is_empty() {
            return;
        }
        if items.len() <= channelkit::MAX_UI_FIELDS
            && items
                .iter()
                .all(|(_, value, description)| value.is_some() && description.is_none())
        {
            self.blocks.push(UiBlock::Fields(
                items
                    .into_iter()
                    .map(|(label, value, _)| UiField {
                        label,
                        value: value.unwrap_or_default(),
                    })
                    .collect(),
            ));
            return;
        }
        let ordered = node["props"]["ordered"].as_bool().unwrap_or(false);
        let lines = items
            .into_iter()
            .enumerate()
            .map(|(i, (title, value, description))| {
                let marker = if ordered {
                    format!("{}.", i + 1)
                } else {
                    "•".into()
                };
                let mut line = format!("{marker} {title}");
                if let Some(value) = value {
                    line.push_str(&format!(" · {value}"));
                }
                if let Some(description) = description {
                    line.push_str(&format!("\n   {description}"));
                }
                line
            })
            .collect::<Vec<_>>();
        self.blocks.push(UiBlock::Text(lines.join("\n")));
    }

    fn table(&mut self, node: &Value) {
        let Some(titles) = node["props"]["columns"].as_array() else {
            return;
        };
        let titles = titles
            .iter()
            .take(channelkit::MAX_UI_TABLE_COLUMNS)
            .map(|t| self.text(&scalar(t)))
            .collect::<Vec<_>>();
        if titles.is_empty() {
            return;
        }
        let all_rows = node["props"]["rows"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let rows = all_rows
            .iter()
            .take(channelkit::MAX_UI_TABLE_ROWS - 1)
            .filter_map(Value::as_array)
            .map(|row| {
                row.iter()
                    .take(titles.len())
                    .map(|cell| self.text(&scalar(cell)))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let explicit = node["props"]["align"].as_array();
        let columns = titles
            .into_iter()
            .enumerate()
            .map(|(i, title)| {
                let stated = explicit
                    .and_then(|a| a.get(i))
                    .and_then(Value::as_str)
                    .and_then(|a| match a {
                        "right" => Some(Align::Right),
                        "center" => Some(Align::Center),
                        "left" => Some(Align::Left),
                        _ => None,
                    });
                if let Some(align) = stated {
                    return UiColumn { title, align };
                }
                let cells = rows
                    .iter()
                    .filter_map(|r| r.get(i))
                    .filter(|c| !c.trim().is_empty())
                    .collect::<Vec<_>>();
                let align = if !cells.is_empty() && cells.iter().all(|c| numeric(c)) {
                    Align::Right
                } else {
                    Align::Left
                };
                UiColumn { title, align }
            })
            .collect();
        let hidden = all_rows.len().saturating_sub(rows.len());
        self.blocks.push(UiBlock::Table(UiTable { columns, rows }));
        if hidden > 0 {
            self.blocks
                .push(UiBlock::Context(format!("{hidden} more rows not shown")));
        }
    }
}

/// A rich message for `text`, or `None` to keep the plain Markdown path.
/// `neutralize` applies the provider's output hygiene to every agent string.
pub fn rich_message(
    text: &str,
    session_id: Option<&str>,
    neutralize: &dyn Fn(&str) -> String,
) -> Option<Ui> {
    let (segments, surfaces) = segments(text)?;
    let mut builder = Builder {
        blocks: Vec::new(),
        session_id,
        nodes: 0,
        buttons: 0,
        neutralize,
    };
    for segment in segments {
        match segment {
            Segment::Markdown(markdown) => {
                if !markdown.trim().is_empty() {
                    let markdown = builder.text(markdown.trim());
                    builder.blocks.push(UiBlock::Text(markdown));
                }
            }
            Segment::Tree(tree) => builder.walk(&tree, 0),
            Segment::Surface(id) => {
                if let Some(tree) = surfaces.tree(&id) {
                    builder.walk(&tree, 0);
                }
            }
        }
    }
    builder.blocks.truncate(channelkit::MAX_UI_BLOCKS);
    Ui::new(builder.blocks).ok()
}

#[cfg(test)]
#[path = "channelkit_ui_tests.rs"]
mod tests;
