//! How a notice reads in Slack.

use chrono::{DateTime, Utc};
use everruns_contracts::permissions::{PermissionDetail, PermissionScope};
use everruns_contracts::runtime::channel::PermissionPrompt;
use everruns_contracts::user_facing_error::codes;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::ACTION_PREFIX;
use crate::channels::slack::permission_cards::choices;
use crate::storage::StuckNoticeRow;

/// Slack draws five buttons in a row; two are the no and Open.
const MAX_CHOICES: usize = 3;
/// Slack's limits are 3000 characters for a section and 2000 for a field.
const MAX_BODY: usize = 2800;
const MAX_FIELD: usize = 600;
const MAX_FIELDS: usize = 8;

/// What a button does, round-tripped through Slack under its signature. What
/// it is about is read from the notice, never from the button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Press {
    #[serde(rename = "n")]
    pub notice: Uuid,
    #[serde(rename = "d")]
    pub does: PressKind,
    /// What a yes allows and for how long.
    #[serde(default, rename = "a", skip_serializing_if = "Option::is_none")]
    pub allow: Option<(String, PermissionScope)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PressKind {
    /// Answer the permission request; a no without `allow`.
    Answer,
    Continue,
    Restart,
}

/// What every notice names.
pub(super) struct About<'a> {
    pub notice: Uuid,
    pub agent: &'a str,
    /// The work's title.
    pub work: &'a str,
    /// The console page of the run.
    pub link: Option<&'a str>,
    /// The Slack user to mention.
    pub mention: Option<&'a str>,
}

pub(super) fn is_slack_user(id: &str) -> bool {
    id.len() >= 2
        && id.len() <= 32
        && id.starts_with(['U', 'W'])
        && id
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// Text somebody else wrote, safe inside `mrkdwn`: Slack reads a mention, a
/// channel-wide call or a link only from `<...>`.
fn plain(text: &str, most: usize) -> String {
    let text = text.trim();
    let mut kept: String = text.chars().take(most).collect();
    if text.chars().count() > most {
        kept.push('…');
    }
    kept.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Same, on one line and without the marks that would end bold text.
pub(super) fn name(text: &str) -> String {
    plain(&text.split_whitespace().collect::<Vec<_>>().join(" "), 200).replace('*', "")
}

/// A time as the reader's own clock shows it.
pub(super) fn clock(at: DateTime<Utc>) -> String {
    format!(
        "<!date^{}^{{time}}|{} UTC>",
        at.timestamp(),
        at.format("%H:%M")
    )
}

fn field(label: &str, value: String) -> Value {
    json!({"type": "mrkdwn", "text": format!("*{label}*\n{value}")})
}

fn section(text: String) -> Value {
    json!({"type": "section", "text": {"type": "mrkdwn", "text": text}})
}

impl About<'_> {
    fn headline(&self, says: &str, title: &str) -> Value {
        let mention = self
            .mention
            .map(|user| format!("<@{user}> "))
            .unwrap_or_default();
        section(format!(
            "{mention}*{}* {says}\n*{}*",
            name(self.agent),
            name(title)
        ))
    }

    fn button(&self, label: &str, press: PressKind, style: Option<&str>, index: usize) -> Value {
        self.press_button(
            label,
            &Press {
                notice: self.notice,
                does: press,
                allow: None,
            },
            style,
            index,
        )
    }

    fn press_button(&self, label: &str, press: &Press, style: Option<&str>, index: usize) -> Value {
        let mut button = json!({
            "type": "button",
            "action_id": format!("{ACTION_PREFIX}{index}"),
            "text": {"type": "plain_text", "text": label.chars().take(75).collect::<String>()},
            // Plain data: nothing to fail on.
            "value": serde_json::to_string(press).unwrap_or_default(),
        });
        if let Some(style) = style {
            button["style"] = json!(style);
        }
        button
    }

    /// The button that opens the run in the console. Slack takes only https.
    fn open(&self) -> Option<Value> {
        let link = self.link.filter(|link| link.starts_with("https://"))?;
        Some(json!({
            "type": "button",
            "action_id": format!("{ACTION_PREFIX}open"),
            "text": {"type": "plain_text", "text": "Open"},
            "url": link,
        }))
    }

    fn with_open(&self, mut buttons: Vec<Value>, blocks: &mut Vec<Value>) {
        buttons.extend(self.open());
        if !buttons.is_empty() {
            blocks.push(json!({"type": "actions", "elements": buttons}));
        }
    }

    /// The work, linked to its run.
    fn work_field(&self) -> Value {
        let work = name(self.work);
        field(
            "Work",
            match self.link.filter(|link| link.starts_with("https://")) {
                // A label may not hold the character that ends it.
                Some(link) => format!("<{link}|{}>", work.replace('|', "/")),
                None => work,
            },
        )
    }

    /// It waits for a permission. `private`: the channel shows what is asked
    /// to nobody but the person who asked, so the facts stay in the console.
    pub(super) fn permission(&self, prompt: &PermissionPrompt, private: bool) -> (Value, String) {
        let title = permission_title(prompt);
        let fallback = format!("{} is waiting for you: {title}", self.agent);
        if private {
            let mut blocks = vec![self.headline("is waiting for your permission.", self.work)];
            self.with_open(Vec::new(), &mut blocks);
            return (
                json!(blocks),
                format!("{} is waiting for your permission.", self.agent),
            );
        }
        let mut fields = vec![self.work_field()];
        let mut rest = prompt.clone();
        rest.request.details = Vec::new();
        for detail in &prompt.request.details {
            match detail {
                PermissionDetail::Fields { fields: facts }
                    if fields.len() + facts.len() <= MAX_FIELDS
                        && facts.iter().all(|f| f.value.chars().count() <= MAX_FIELD) =>
                {
                    fields.extend(
                        facts
                            .iter()
                            .map(|fact| field(&name(&fact.label), plain(&fact.value, MAX_FIELD))),
                    );
                }
                other => rest.request.details.push(other.clone()),
            }
        }
        let mut blocks = vec![
            self.headline("is waiting for you.", &title),
            json!({"type": "section", "fields": fields}),
        ];
        let body: String = rest
            .text()
            .split_once('\n')
            .map(|(_, body)| body.to_string())
            .unwrap_or_default();
        let whole = body.chars().count() <= MAX_BODY;
        if !body.is_empty() {
            blocks.push(section(plain(&body, MAX_BODY)));
        }
        let mut buttons = Vec::new();
        // Nobody allows from here what they could not read here in full.
        if whole {
            for (index, (label, allow)) in choices(prompt, MAX_CHOICES)
                .unwrap_or_default()
                .into_iter()
                .enumerate()
            {
                let press = Press {
                    notice: self.notice,
                    does: PressKind::Answer,
                    allow: Some(allow),
                };
                let style = (index == 0).then_some("primary");
                buttons.push(self.press_button(&label, &press, style, index));
            }
        } else {
            blocks.push(section(
                "_The rest does not fit here. Open it to read and allow it._".into(),
            ));
        }
        buttons.push(self.button("Don't allow", PressKind::Answer, None, buttons.len()));
        self.with_open(buttons, &mut blocks);
        (json!(blocks), fallback)
    }

    /// It stopped and only a person can fix why.
    pub(super) fn stopped(&self, stop: &Stop, ran: chrono::Duration) -> (Value, String) {
        let says = format!("stopped: {}", stop.why);
        let minutes = ran.num_minutes();
        let after = match minutes {
            0 => "After less than a minute.".to_string(),
            1 => "After 1 minute.".to_string(),
            minutes => format!("After {minutes} minutes."),
        };
        let mut blocks = vec![
            self.headline(&says, self.work),
            json!({"type": "section", "fields": [
                field("Stopped", format!("{after} The work so far is saved.")),
                field("To fix", stop.fix.clone()),
            ]}),
        ];
        let buttons = vec![self.button("Continue", PressKind::Continue, Some("primary"), 0)];
        self.with_open(buttons, &mut blocks);
        (json!(blocks), format!("{} {says}", self.agent))
    }

    /// It says it works, and nothing happens.
    pub(super) fn silent(
        &self,
        silence: chrono::Duration,
        last_step: Option<(&str, DateTime<Utc>)>,
    ) -> (Value, String) {
        let says = format!("has done nothing for {} minutes.", silence.num_minutes());
        let mut blocks = vec![self.headline(&says, self.work)];
        if let Some((step, at)) = last_step {
            blocks.push(json!({"type": "section", "fields": [
                field("Last step", format!("{}, started {}", name(step), clock(at))),
            ]}));
        }
        let buttons = vec![self.button("Stop and try again", PressKind::Restart, None, 0)];
        self.with_open(buttons, &mut blocks);
        (json!(blocks), format!("{} {says}", self.agent))
    }
}

/// What a permission request asks for, in one line.
pub(super) fn permission_title(prompt: &PermissionPrompt) -> String {
    prompt
        .text()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect()
}

/// The message once the problem is over: what it was about and how it ended.
/// `outcome` is written here or by [`super::clicks`], in `mrkdwn`.
pub(super) fn solved(notice: &StuckNoticeRow, ts: &str, outcome: &str) -> Value {
    json!({
        "channel": notice.slack_channel,
        "ts": ts,
        "text": format!("{}: {outcome}", name(&notice.title)),
        "blocks": [section(format!("*{}*\n{outcome}", name(&notice.title)))],
    })
}

/// Why a run stopped and what a person can do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stop {
    pub why: String,
    pub fix: String,
}

impl Stop {
    /// `None` for a stop that needs nobody here: the agent retries it, the
    /// agent that asked for the work decides, or it goes on by itself.
    pub(super) fn read(error: &Value) -> Option<Self> {
        let fields = &error["fields"];
        // The shard starts the turn again once there are credits.
        if fields["credit_wait"].as_bool() == Some(true) {
            return None;
        }
        let provider = provider_name(fields["provider"].as_str());
        let stop = |why: String, fix: String| {
            Some(Self {
                why,
                fix: format!("{fix}, then press Continue"),
            })
        };
        match error["code"].as_str()? {
            codes::PROVIDER_QUOTA_EXHAUSTED => stop(
                format!("{provider} is out of credits."),
                format!("Add credits at {provider}"),
            ),
            codes::PROVIDER_USAGE_LIMIT_REACHED => stop(
                format!("the usage limit at {provider} is reached."),
                format!("Raise the limit at {provider} or wait until it resets"),
            ),
            codes::PROVIDER_MISCONFIGURED => stop(
                format!("{provider} refused the key or its settings."),
                "Check the provider in Models".into(),
            ),
            codes::PROVIDER_ATTESTATION_REQUIRED => stop(
                format!("{provider} wants something confirmed first."),
                format!("Confirm it at {provider}"),
            ),
            codes::BUDGET_EXHAUSTED => {
                stop("its budget is used up.".into(), "Raise the budget".into())
            }
            codes::BUDGET_PAUSED => {
                stop("its budget is paused.".into(), "Resume the budget".into())
            }
            codes::MODEL_UNAVAILABLE => stop(
                "its model is not available.".into(),
                "Choose another model for the agent".into(),
            ),
            codes::MODEL_NOT_CONFIGURED => stop(
                "it has no model.".into(),
                "Choose a model for the agent".into(),
            ),
            crate::domains::sessions::turn_watch::SEALED => match fields["reason"].as_str() {
                Some("budget") => stop("its budget is used up.".into(), "Raise the budget".into()),
                _ => stop(
                    "it repeated the same steps without getting further.".into(),
                    "Open it to see what holds it up".into(),
                ),
            },
            _ => None,
        }
    }
}

/// A provider as people write it.
fn provider_name(id: Option<&str>) -> String {
    match id.map(str::to_ascii_lowercase).as_deref() {
        None | Some("") => "the AI provider".into(),
        Some("openrouter") => "OpenRouter".into(),
        Some("openai" | "openai_responses" | "openai_completions") => "OpenAI".into(),
        Some("anthropic") => "Anthropic".into(),
        Some("gemini" | "google") => "Google".into(),
        Some(_) => name(id.unwrap_or_default()),
    }
}
