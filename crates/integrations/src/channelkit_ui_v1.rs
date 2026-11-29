//! A2UI 1.0 surfaces (what the `a2ui` capability teaches) read into the
//! component tree the chat builder draws.
//!
//! Decisions:
//! - Operations are applied in order across every fence of one reply, so a later
//!   `updateComponents` or `updateDataModel` refines a surface drawn earlier. A
//!   surface is drawn once, where its `createSurface` appeared; a deleted one is
//!   not drawn.
//! - Data bindings resolve against the final data model. Only the functions a
//!   chat can evaluate without the browser are computed (`@index`,
//!   `formatString` over paths, `formatNumber`, `formatCurrency`, `pluralize`);
//!   any other function value leaves its prop empty rather than guessing.
//! - A chart becomes a table of its data, which says the same thing in a chat.
use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::{MAX_DEPTH, MAX_NODES};

#[derive(Default)]
struct Surface {
    data: Value,
    components: HashMap<String, Value>,
    deleted: bool,
}

/// Every surface the reply's fences built.
#[derive(Default)]
pub(super) struct Surfaces {
    map: HashMap<String, Surface>,
}

/// `node` as an object, replacing anything else with an empty one.
fn object(node: &mut Value) -> Option<&mut Map<String, Value>> {
    if !node.is_object() {
        *node = json!({});
    }
    node.as_object_mut()
}

/// Write `value` at a JSON pointer, creating objects on the way; `null` deletes.
fn set_path(root: &mut Value, path: &str, value: Value) -> Option<()> {
    let parts = path
        .split('/')
        .filter(|p| !p.is_empty())
        .map(|p| p.replace("~1", "/").replace("~0", "~"))
        .collect::<Vec<_>>();
    let Some((last, parents)) = parts.split_last() else {
        *root = if value.is_null() { json!({}) } else { value };
        return Some(());
    };
    let mut node = root;
    for part in parents {
        node = object(node)?
            .entry(part.clone())
            .or_insert_with(|| json!({}));
    }
    if let Value::Array(items) = node
        && let Ok(index) = last.parse::<usize>()
    {
        if value.is_null() {
            if index < items.len() {
                items.remove(index);
            }
        } else if index < items.len() {
            items[index] = value;
        } else if index == items.len() {
            items.push(value);
        }
        return Some(());
    }
    let object = object(node)?;
    if value.is_null() {
        object.remove(last);
    } else {
        object.insert(last.clone(), value);
    }
    Some(())
}

impl Surfaces {
    /// Apply one fence of operations. Returns the surfaces it created, in order,
    /// or `None` when a line is not a JSON object.
    pub(super) fn apply(&mut self, body: &str) -> Option<Vec<String>> {
        let mut created = Vec::new();
        for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let op = serde_json::from_str::<Value>(line).ok()?;
            op.as_object()?;
            if let Some(create) = op.get("createSurface") {
                let Some(id) = create.get("surfaceId").and_then(Value::as_str) else {
                    continue;
                };
                if self.map.contains_key(id) {
                    continue;
                }
                let mut surface = Surface {
                    data: create
                        .get("dataModel")
                        .filter(|d| d.is_object())
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                    ..Surface::default()
                };
                surface.add(create.get("components"));
                self.map.insert(id.to_owned(), surface);
                created.push(id.to_owned());
            } else if let Some(update) = op.get("updateComponents") {
                if let Some(surface) = self.get_mut(update) {
                    surface.add(update.get("components"));
                }
            } else if let Some(update) = op.get("updateDataModel") {
                let path = update
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("/")
                    .to_owned();
                let value = update.get("value").cloned().unwrap_or(Value::Null);
                if let Some(surface) = self.get_mut(update) {
                    set_path(&mut surface.data, &path, value);
                }
            } else if let Some(delete) = op.get("deleteSurface")
                && let Some(surface) = self.get_mut(delete)
            {
                surface.deleted = true;
            }
        }
        Some(created)
    }

    fn get_mut(&mut self, op: &Value) -> Option<&mut Surface> {
        self.map.get_mut(op.get("surfaceId")?.as_str()?)
    }

    /// The drawable tree of a surface, in the builder's `{type, props, children}`
    /// shape.
    pub(super) fn tree(&self, id: &str) -> Option<Value> {
        let surface = self.map.get(id).filter(|s| !s.deleted)?;
        Convert { surface, nodes: 0 }.component("root", Scope::default(), 0)
    }
}

impl Surface {
    fn add(&mut self, components: Option<&Value>) {
        for component in components.and_then(Value::as_array).into_iter().flatten() {
            let Some(id) = component.get("id").and_then(Value::as_str) else {
                continue;
            };
            if self.components.len() >= MAX_NODES && !self.components.contains_key(id) {
                continue;
            }
            self.components.insert(id.to_owned(), component.clone());
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Scope<'a> {
    item: Option<(&'a Value, usize)>,
}

struct Convert<'a> {
    surface: &'a Surface,
    nodes: usize,
}

fn node(kind: &str, props: Value, children: Vec<Value>) -> Value {
    json!({"type": kind, "props": props, "children": children})
}

fn text_of(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

fn format_number(value: &Value, decimals: Option<u64>) -> Option<String> {
    let number = value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())?;
    let decimals = decimals.unwrap_or(if number.fract() == 0.0 { 0 } else { 2 }) as usize;
    let fixed = format!("{:.*}", decimals.min(6), number.abs());
    let (whole, fraction) = fixed.split_once('.').unwrap_or((&fixed, ""));
    let mut grouped = String::new();
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let sign = if number < 0.0 { "-" } else { "" };
    Some(if fraction.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{fraction}")
    })
}

impl<'a> Convert<'a> {
    fn lookup(&self, path: &str, scope: Scope<'a>) -> Option<&'a Value> {
        if path.starts_with('/') {
            self.surface.data.pointer(path)
        } else {
            let (item, _) = scope.item?;
            if path.is_empty() || path == "." {
                Some(item)
            } else {
                item.pointer(&format!("/{path}"))
            }
        }
    }

    /// A prop value with bindings and computable functions resolved.
    fn resolve(&self, value: &Value, scope: Scope<'a>) -> Value {
        match value {
            Value::Object(object) => {
                if let Some(path) = object.get("@path").and_then(Value::as_str) {
                    return self.lookup(path, scope).cloned().unwrap_or(Value::Null);
                }
                if let Some(call) = object.get("@call").and_then(Value::as_str) {
                    let args = object.get("args").cloned().unwrap_or_else(|| json!({}));
                    return self.call(call, &args, scope).unwrap_or(Value::Null);
                }
                Value::Object(
                    object
                        .iter()
                        .map(|(k, v)| (k.clone(), self.resolve(v, scope)))
                        .collect::<Map<_, _>>(),
                )
            }
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.resolve(v, scope)).collect())
            }
            other => other.clone(),
        }
    }

    fn call(&self, name: &str, args: &Value, scope: Scope<'a>) -> Option<Value> {
        let arg = |key: &str| args.get(key).map(|v| self.resolve(v, scope));
        match name {
            "@index" => {
                let offset = arg("offset").and_then(|v| v.as_u64()).unwrap_or(0);
                Some(json!(scope.item?.1 as u64 + offset))
            }
            "formatString" => self
                .interpolate(args.get("value")?.as_str()?, scope)
                .map(Value::from),
            "formatNumber" => {
                format_number(&arg("value")?, arg("decimals").and_then(|v| v.as_u64()))
                    .map(Value::from)
            }
            "formatCurrency" => {
                let amount = format_number(
                    &arg("value")?,
                    Some(arg("decimals").and_then(|v| v.as_u64()).unwrap_or(2)),
                )?;
                let currency = arg("currency")?.as_str()?.to_uppercase();
                let (sign, amount) = amount
                    .strip_prefix('-')
                    .map_or(("", amount.as_str()), |rest| ("-", rest));
                Some(Value::from(match currency.as_str() {
                    "USD" => format!("{sign}${amount}"),
                    "EUR" => format!("{sign}€{amount}"),
                    "GBP" => format!("{sign}£{amount}"),
                    other => format!("{sign}{amount} {other}"),
                }))
            }
            "pluralize" => {
                let count = arg("value")?.as_f64()?;
                let form = match count {
                    0.0 => arg("zero"),
                    1.0 => arg("one"),
                    2.0 => arg("two"),
                    _ => None,
                };
                form.filter(Value::is_string).or_else(|| arg("other"))
            }
            _ => None,
        }
    }

    /// `formatString` with `${path}` placeholders; `None` if one cannot be read.
    fn interpolate(&self, template: &str, scope: Scope<'a>) -> Option<String> {
        let mut out = String::new();
        let mut rest = template;
        while let Some(at) = rest.find("${") {
            if rest[..at].ends_with('\\') {
                out.push_str(&rest[..at - 1]);
                out.push_str("${");
                rest = &rest[at + 2..];
                continue;
            }
            out.push_str(&rest[..at]);
            let end = rest[at..].find('}')? + at;
            let path = rest[at + 2..end].trim();
            if path.contains(['(', ' ', '\'']) {
                return None;
            }
            out.push_str(&text_of(self.lookup(path, scope)?).unwrap_or_default());
            rest = &rest[end + 1..];
        }
        out.push_str(rest);
        Some(out)
    }

    fn prop(&self, component: &Value, name: &str, scope: Scope<'a>) -> Value {
        component
            .get(name)
            .map(|v| self.resolve(v, scope))
            .unwrap_or(Value::Null)
    }

    fn string(&self, component: &Value, name: &str, scope: Scope<'a>) -> Option<String> {
        text_of(&self.prop(component, name, scope))
    }

    fn children(&mut self, component: &Value, scope: Scope<'a>, depth: usize) -> Vec<Value> {
        let mut out = Vec::new();
        if let Some(child) = component.get("child").and_then(Value::as_str) {
            out.extend(self.component(child, scope, depth + 1));
        }
        match component.get("children") {
            Some(Value::Array(ids)) => {
                for id in ids.iter().filter_map(Value::as_str) {
                    out.extend(self.component(id, scope, depth + 1));
                }
            }
            Some(Value::Object(template)) => {
                let id = template.get("componentId").and_then(Value::as_str);
                let items = template
                    .get("path")
                    .and_then(Value::as_str)
                    .and_then(|path| self.lookup(path, scope))
                    .and_then(Value::as_array);
                if let (Some(id), Some(items)) = (id, items) {
                    for (index, item) in items.iter().enumerate() {
                        let scope = Scope {
                            item: Some((item, index)),
                        };
                        out.extend(self.component(id, scope, depth + 1));
                    }
                }
            }
            _ => {}
        }
        for tab in component
            .get("tabs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(title) = tab.get("title").and_then(text_of) {
                out.push(node("Heading", json!({"text": title, "level": 3}), vec![]));
            }
            if let Some(child) = tab.get("child").and_then(Value::as_str) {
                out.extend(self.component(child, scope, depth + 1));
            }
        }
        out
    }

    fn component(&mut self, id: &str, scope: Scope<'a>, depth: usize) -> Option<Value> {
        self.nodes += 1;
        if depth > MAX_DEPTH || self.nodes > MAX_NODES {
            return None;
        }
        let surface = self.surface;
        let c = surface.components.get(id)?;
        let name = c.get("component")?.as_str()?;
        let s = |key: &str| self.string(c, key, scope);
        Some(match name {
            "Title" => {
                let level = match s("size").as_deref() {
                    Some("xl" | "2xl" | "3xl" | "4xl" | "5xl") => 1,
                    _ => 3,
                };
                node(
                    "Heading",
                    json!({"text": s("text")?, "level": level}),
                    vec![],
                )
            }
            "Text" | "Label" | "Markdown" | "ShimmerText" | "Caption" | "Bold" | "Italic"
            | "Underline" | "Strikethrough" | "Blockquote" => {
                let Some(text) = s("text") else {
                    let children = self.children(c, scope, depth);
                    return Some(node("Group", json!({}), children));
                };
                let strong = c.get("strong").and_then(Value::as_bool) == Some(true)
                    || matches!(s("fontWeight").as_deref(), Some("semibold" | "bold"));
                let text = match name {
                    "Bold" => format!("**{text}**"),
                    "Italic" => format!("_{text}_"),
                    "Strikethrough" => format!("~~{text}~~"),
                    "Blockquote" => format!("> {text}"),
                    _ if strong => format!("**{text}**"),
                    _ => text,
                };
                let muted = name == "Caption"
                    || matches!(
                        s("color").as_deref(),
                        Some("secondary" | "tertiary" | "muted" | "subtle")
                    );
                let tone = if muted { "muted" } else { "default" };
                node("Text", json!({"text": text, "tone": tone}), vec![])
            }
            "Badge" => node("Badge", json!({"label": s("label")?}), vec![]),
            "Code" | "Math" => node(
                "CodeBlock",
                json!({
                    "code": s("text").or_else(|| s("value"))?,
                    "language": s("language").unwrap_or_default(),
                }),
                vec![],
            ),
            "Link" => {
                let text = s("text")?;
                let text = match s("href") {
                    Some(href) if href.starts_with("https://") => format!("[{text}]({href})"),
                    _ => text,
                };
                node("Text", json!({"text": text}), vec![])
            }
            "LinkCard" => {
                let title = s("title")?;
                let mut text = match s("href") {
                    Some(href) if href.starts_with("https://") => format!("**[{title}]({href})**"),
                    _ => format!("**{title}**"),
                };
                if let Some(description) = s("description") {
                    text.push('\n');
                    text.push_str(&description);
                }
                node("Text", json!({"text": text}), vec![])
            }
            "Divider" => {
                if s("axis").as_deref() == Some("vertical") {
                    return None;
                }
                node("Separator", json!({}), vec![])
            }
            "Image" => node(
                "Image",
                json!({"src": s("url")?, "alt": s("description").unwrap_or_else(|| "image".into())}),
                vec![],
            ),
            "Button" => {
                let label = s("label").or_else(|| s("text"))?;
                let action = self
                    .action(c.get("onClick").unwrap_or(&Value::Null), scope)
                    .or_else(|| s("href").map(|url| json!({"type": "open_url", "url": url})));
                let variant = s("variant").unwrap_or_default();
                node(
                    "Button",
                    json!({"label": label, "variant": variant, "action": action}),
                    vec![],
                )
            }
            "FollowUp" => {
                let items = self.prop(c, "items", scope);
                let buttons = items
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| {
                        let label =
                            text_of(item).or_else(|| item.get("label").and_then(text_of))?;
                        let message = item
                            .get("message")
                            .and_then(text_of)
                            .unwrap_or(label.clone());
                        Some(node(
                            "Button",
                            json!({"label": label, "action": {"type": "message", "text": message}}),
                            vec![],
                        ))
                    })
                    .collect();
                node("ButtonGroup", json!({}), buttons)
            }
            "EntityCard" => {
                let mut text = format!("**{}**", s("title")?);
                for key in ["subtitle", "description"] {
                    if let Some(line) = s(key) {
                        text.push('\n');
                        text.push_str(&line);
                    }
                }
                let actions = self.prop(c, "actions", scope);
                let buttons = actions
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| {
                        Some(node(
                            "Button",
                            json!({
                                "label": a.get("label").and_then(text_of)?,
                                "action": {"type": "open_url", "url": a.get("href").and_then(text_of)?},
                            }),
                            vec![],
                        ))
                    })
                    .collect();
                node(
                    "Group",
                    json!({}),
                    vec![
                        node("Text", json!({"text": text}), vec![]),
                        node("ButtonGroup", json!({}), buttons),
                    ],
                )
            }
            "Table" => self.table(c, scope)?,
            "Chart" => self.chart(c, scope),
            "List" => {
                let items = self.prop(c, "items", scope);
                let ordered = s("marker").as_deref() == Some("number");
                let children = match items.as_array() {
                    Some(items) => items
                        .iter()
                        .filter_map(|item| {
                            let (label, value, description) = match item {
                                Value::Object(_) => (
                                    item.get("label").and_then(text_of)?,
                                    item.get("value").and_then(text_of),
                                    item.get("description").and_then(text_of),
                                ),
                                other => (text_of(other)?, None, None),
                            };
                            Some(list_item(label, value, description))
                        })
                        .collect(),
                    None => self.children(c, scope, depth),
                };
                node("List", json!({"ordered": ordered}), children)
            }
            "ListItem" => list_item(s("label")?, s("value"), s("description")),
            "ImageGrid" => {
                let images = self.prop(c, "images", scope);
                let children = images
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|image| {
                        Some(node(
                            "Image",
                            json!({
                                "src": image.get("url").and_then(text_of)?,
                                "alt": image.get("description").and_then(text_of).unwrap_or_else(|| "image".into()),
                                "caption": image.get("caption").and_then(text_of),
                            }),
                            vec![],
                        ))
                    })
                    .collect();
                node("Group", json!({}), children)
            }
            "CarouselMediaItem" => node(
                "Image",
                json!({"src": s("url")?, "alt": s("description").unwrap_or_else(|| "image".into())}),
                vec![],
            ),
            "Video" => {
                let url = s("url").filter(|u| u.starts_with("https://"))?;
                let title = s("title").unwrap_or_else(|| "Video".into());
                node(
                    "Text",
                    json!({"text": format!("▶️ [{title}]({url})")}),
                    vec![],
                )
            }
            "Form" => node("Form", json!({}), vec![]),
            // Inputs only work in the session, and a Form says so once.
            "TextField" | "TextArea" | "Select" | "CheckBox" | "Radio" | "RadioGroup"
            | "Slider" | "SegmentedControl" | "ChoicePicker" | "DateTimeInput" | "Spacer"
            | "Icon" | "Favicon" | "Svg" | "PulseIndicator" | "HtmlView" | "AudioPlayer"
            | "Citation" | "Map" | "FlashcardFlip" => return None,
            "Row" => {
                let children = self.children(c, scope, depth);
                node("Stack", json!({"direction": "row"}), children)
            }
            "Box" => {
                let direction = s("direction").unwrap_or_else(|| "col".into());
                let children = self.children(c, scope, depth);
                node("Stack", json!({"direction": direction}), children)
            }
            _ => {
                let children = self.children(c, scope, depth);
                node("Group", json!({}), children)
            }
        })
    }

    /// A Button's raw `onClick` as the builder's action shape. The function
    /// call itself is not evaluated, only its URL argument.
    fn action(&self, on_click: &Value, scope: Scope<'a>) -> Option<Value> {
        let resolved = |pointer: &str| {
            on_click
                .pointer(pointer)
                .map(|v| self.resolve(v, scope))
                .as_ref()
                .and_then(text_of)
        };
        if let Some(message) = resolved("/event/userMessage") {
            return Some(json!({"type": "message", "text": message}));
        }
        let call = on_click.get("functionCall")?;
        (call.get("@call")?.as_str()? == "openUrl")
            .then(|| json!({"type": "open_url", "url": resolved("/functionCall/args/url")}))
    }

    fn cell(&self, cell: &Value, scope: Scope<'a>) -> Value {
        let Some(id) = cell.get("componentId").and_then(Value::as_str) else {
            return text_of(cell).map(Value::from).unwrap_or(Value::Null);
        };
        let Some(component) = self.surface.components.get(id) else {
            return Value::Null;
        };
        ["text", "label", "value"]
            .iter()
            .find_map(|key| self.string(component, key, scope))
            .map(Value::from)
            .unwrap_or(Value::Null)
    }

    fn table(&self, c: &Value, scope: Scope<'a>) -> Option<Value> {
        let columns = self.prop(c, "columns", scope);
        let Some(columns) = columns.as_array().filter(|c| !c.is_empty()) else {
            // Row-by-row tables (TableRow children) are left to the session.
            return Some(node(
                "Text",
                json!({"text": "A table is shown in the Everruns session.", "tone": "muted"}),
                vec![],
            ));
        };
        let titles = columns
            .iter()
            .map(|column| match column {
                Value::Object(_) => column
                    .get("label")
                    .and_then(text_of)
                    .unwrap_or_else(|| self.cell(column, scope).as_str().unwrap_or("").into()),
                other => text_of(other).unwrap_or_default(),
            })
            .collect::<Vec<_>>();
        let align = columns
            .iter()
            .map(|column| match column.get("align").and_then(Value::as_str) {
                Some("end" | "right") => "right",
                Some("center") => "center",
                Some("start" | "left") => "left",
                _ => "",
            })
            .collect::<Vec<_>>();
        let rows = self.prop(c, "rows", scope);
        let rows = rows
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_array)
            .map(|row| {
                row.iter()
                    .map(|cell| self.cell(cell, scope))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let table = node(
            "Table",
            json!({"columns": titles, "rows": rows, "align": align}),
            vec![],
        );
        Some(match self.string(c, "caption", scope) {
            Some(caption) => node(
                "Group",
                json!({}),
                vec![
                    table,
                    node("Text", json!({"text": caption, "tone": "muted"}), vec![]),
                ],
            ),
            None => table,
        })
    }

    fn chart(&self, c: &Value, scope: Scope<'a>) -> Value {
        let title = self.string(c, "title", scope);
        let mut children = Vec::new();
        if let Some(title) = &title {
            children.push(node("Heading", json!({"text": title, "level": 3}), vec![]));
        }
        let data = self.prop(c, "data", scope);
        let x_key = self.string(c, "xKey", scope);
        let series = self.prop(c, "series", scope);
        let series = series
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| match s {
                Value::Object(_) => {
                    let key = s.get("key").and_then(text_of)?;
                    let label = s.get("label").and_then(text_of).unwrap_or(key.clone());
                    Some((key, label))
                }
                other => text_of(other).map(|k| (k.clone(), k)),
            })
            .collect::<Vec<_>>();
        match (data.as_array(), x_key) {
            (Some(points), Some(x_key)) if !points.is_empty() && !series.is_empty() => {
                let mut columns = vec![x_key.clone()];
                columns.extend(series.iter().map(|(_, label)| label.clone()));
                let rows = points
                    .iter()
                    .map(|point| {
                        std::iter::once(&x_key)
                            .chain(series.iter().map(|(key, _)| key))
                            .map(|key| point.get(key).cloned().unwrap_or(Value::Null))
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
                children.push(node(
                    "Table",
                    json!({"columns": columns, "rows": rows}),
                    vec![],
                ));
            }
            _ => children.push(node(
                "Text",
                json!({"text": "A chart is shown in the Everruns session.", "tone": "muted"}),
                vec![],
            )),
        }
        node("Group", json!({}), children)
    }
}

fn list_item(label: String, value: Option<String>, description: Option<String>) -> Value {
    node(
        "ListItem",
        json!({"title": label, "value": value, "description": description}),
        vec![],
    )
}
