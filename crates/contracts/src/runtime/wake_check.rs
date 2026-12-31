//! Wake checks: decide before an agent wakes.
//!
//! A trigger's or a schedule's message can carry a check. The turn it starts
//! runs the check first and reaches the agent's model only when the check
//! passes, so most events and most polls cost no agent turn.
//!
//! Decisions:
//! - A check can only wake or skip. It never approves anything, picks tools or
//!   changes instructions, so hostile text in an event can at worst cause one
//!   wasted wake-up or one skip, which the delivery history shows.
//! - A check that breaks (a script error, no decision model, a timeout) wakes
//!   the agent: silence must never be the result of a fault.
//! - The check travels on the message under a reserved metadata key, so both
//!   data planes and embedded hosts run it the same way and only the platform
//!   can set it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::saved_scripts::ScriptRun;

/// Message metadata key carrying a [`WakeCheck`]. Reserved: client-supplied
/// metadata loses it (`strip_reserved_message_metadata`).
pub const WAKE_CHECK_METADATA_KEY: &str = "everruns_wake_check";

/// How the id of a check's own tool call starts. Its result is read by the
/// check, not only by a model, so it is never replaced by a shortened view.
pub const WAKE_CHECK_CALL_PREFIX: &str = "wake_check_";

/// Whether `message` is the tool call a check made, not an answer of the model.
pub fn is_check_call(message: &super::message::RuntimeMessage) -> bool {
    let calls = message.tool_calls();
    !calls.is_empty()
        && calls
            .iter()
            .all(|call| call.id.starts_with(WAKE_CHECK_CALL_PREFIX))
}

/// Threshold when the author gives none.
pub const DEFAULT_WAKE_THRESHOLD: f64 = 0.5;

/// Longest question, in characters.
pub const MAX_QUESTION_CHARS: usize = 1_000;

/// Longest silence a thread condition can wait for: one week.
pub const MAX_SILENT_MINUTES: u32 = 7 * 24 * 60;

fn default_threshold() -> f64 {
    DEFAULT_WAKE_THRESHOLD
}

/// One yes/no question the organization's decision model answers before the
/// agent wakes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WakeIf {
    /// The question, answered yes to wake the agent.
    #[cfg_attr(
        feature = "openapi",
        schema(example = "Does this comment ask the maintainers to do something?")
    )]
    pub question: String,
    /// Wake at this probability of yes or above, from 0 to 1.
    #[serde(default = "default_threshold")]
    #[cfg_attr(feature = "openapi", schema(example = 0.5))]
    pub threshold: f64,
}

impl WakeIf {
    /// The question trimmed and both fields checked, or what is wrong.
    pub fn validated(mut self) -> Result<Self, String> {
        self.question = self.question.trim().to_string();
        if self.question.is_empty() {
            return Err("wake_if needs a question".into());
        }
        if self.question.chars().count() > MAX_QUESTION_CHARS {
            return Err(format!(
                "wake_if.question can be at most {MAX_QUESTION_CHARS} characters"
            ));
        }
        if !(0.0..=1.0).contains(&self.threshold) {
            return Err("wake_if.threshold must be between 0 and 1".into());
        }
        Ok(self)
    }
}

/// A built-in condition a schedule waits for, read with one tool call and no
/// model. Exactly one of `thread_id` and `pull_request` is set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WakeWhen {
    /// Wake when this thread has finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "openapi",
        schema(example = "session_01933b5a00007000800000000000001")
    )]
    pub thread_id: Option<String>,
    /// With `thread_id`: also wake when the thread wrote nothing for this many
    /// minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = 30))]
    pub silent_minutes: Option<u32>,
    /// Wake when every check of this pull request (`owner/repo#12`) finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "openapi", schema(example = "acme/api#12"))]
    pub pull_request: Option<String>,
}

impl WakeWhen {
    /// `pull_request` as owner, repository and number.
    pub fn pull_request_parts(&self) -> Option<(&str, &str, u64)> {
        let (repository, number) = self.pull_request.as_deref()?.split_once('#')?;
        let (owner, repo) = repository.split_once('/')?;
        let word = |text: &str| {
            !text.is_empty()
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        let number = number.parse().ok().filter(|number| *number > 0)?;
        (word(owner) && word(repo)).then_some((owner, repo, number))
    }

    /// The condition, or what is wrong with it.
    pub fn validated(self) -> Result<Self, String> {
        match (&self.thread_id, &self.pull_request) {
            (Some(thread), None) => {
                if thread.parse::<crate::typed_id::SessionId>().is_err() {
                    return Err("wake_when.thread_id is not a thread id".into());
                }
                if self
                    .silent_minutes
                    .is_some_and(|minutes| minutes == 0 || minutes > MAX_SILENT_MINUTES)
                {
                    return Err(format!(
                        "wake_when.silent_minutes must be between 1 and {MAX_SILENT_MINUTES}"
                    ));
                }
            }
            (None, Some(_)) => {
                if self.silent_minutes.is_some() {
                    return Err("wake_when.silent_minutes goes with thread_id".into());
                }
                if self.pull_request_parts().is_none() {
                    return Err("wake_when.pull_request must look like owner/repo#12".into());
                }
            }
            _ => return Err("wake_when needs either thread_id or pull_request".into()),
        }
        Ok(self)
    }
}

/// What must hold before the message it travels on reaches the agent's model.
/// The steps run in order: the script or built-in condition, then the question.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct WakeCheck {
    /// A saved script to run first. Printing nothing skips the wake-up when
    /// `wake_agent_on_output` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<ScriptRun>,
    /// A built-in condition to read first, instead of a script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_when: Option<WakeWhen>,
    /// A question to ask the decision model last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_if: Option<WakeIf>,
    /// The checked session only decides: when the check passes, the message
    /// goes to another conversation and this session's model is not called.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hand_off: bool,
}

impl WakeCheck {
    /// The reserved metadata entry that puts this check on a message.
    pub fn metadata(&self) -> Option<(String, Value)> {
        Some((
            WAKE_CHECK_METADATA_KEY.to_string(),
            serde_json::to_value(self).ok()?,
        ))
    }

    /// The check a message's metadata carries, if any.
    pub fn from_metadata(
        metadata: Option<&std::collections::HashMap<String, Value>>,
    ) -> Option<Self> {
        serde_json::from_value(metadata?.get(WAKE_CHECK_METADATA_KEY)?.clone()).ok()
    }

    /// Whether there is anything to check.
    pub fn is_empty(&self) -> bool {
        self.script.is_none() && self.wake_when.is_none() && self.wake_if.is_none()
    }

    /// The check a schedule asks for, or what is wrong with it. A script on a
    /// schedule is always a check: it wakes the agent when it prints
    /// something and when it fails.
    pub fn for_schedule(
        script: Option<(String, Option<Value>)>,
        wake_when: Option<WakeWhen>,
        wake_if: Option<WakeIf>,
    ) -> Result<Option<Self>, String> {
        if script.is_some() && wake_when.is_some() {
            return Err("use either script or wake_when, not both".into());
        }
        let script = script
            .map(|(name, input)| {
                if !super::saved_scripts::is_valid_script_name(&name) {
                    return Err(format!("'{name}' is not a saved script name"));
                }
                if input.as_ref().is_some_and(|input| !input.is_object()) {
                    return Err("script input must be a JSON object".to_string());
                }
                Ok(ScriptRun {
                    script: name,
                    input,
                    wake_agent_on_failure: true,
                    wake_agent_on_output: true,
                })
            })
            .transpose()?;
        let check = Self {
            script,
            wake_when: wake_when.map(WakeWhen::validated).transpose()?,
            wake_if: wake_if.map(WakeIf::validated).transpose()?,
            hand_off: false,
        };
        Ok((!check.is_empty()).then_some(check))
    }
}

/// How a wake check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum WakeOutcome {
    /// The check did not pass; the agent was not woken.
    Skipped,
    /// The check passed and the agent was woken.
    Woke,
    /// The check itself broke, so the agent was woken.
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_question_defaults_its_threshold_and_is_checked() {
        let wake_if: WakeIf = serde_json::from_value(json!({"question": " Urgent? "})).unwrap();
        assert_eq!(wake_if.threshold, DEFAULT_WAKE_THRESHOLD);
        assert_eq!(wake_if.validated().unwrap().question, "Urgent?");
        for (question, threshold) in [
            (" ", 0.5),
            ("ok?", 1.1),
            ("ok?", -0.1),
            ("ok?", f64::NAN),
            (&*"x".repeat(MAX_QUESTION_CHARS + 1), 0.5),
        ] {
            let wake_if = WakeIf {
                question: question.into(),
                threshold,
            };
            assert!(wake_if.clone().validated().is_err(), "{threshold}");
        }
    }

    #[test]
    fn a_condition_names_one_thread_or_one_pull_request() {
        let thread = crate::typed_id::SessionId::new().to_string();
        let ok = [
            json!({"thread_id": thread}),
            json!({"thread_id": thread, "silent_minutes": 30}),
            json!({"pull_request": "acme/api#12"}),
        ];
        for value in ok {
            let when: WakeWhen = serde_json::from_value(value.clone()).unwrap();
            assert!(when.validated().is_ok(), "{value}");
        }
        let bad = [
            json!({}),
            json!({"thread_id": "nope"}),
            json!({"thread_id": thread, "silent_minutes": 0}),
            json!({"thread_id": thread, "pull_request": "acme/api#12"}),
            json!({"pull_request": "acme/api#12", "silent_minutes": 5}),
            json!({"pull_request": "acme/api"}),
            json!({"pull_request": "acme/api#0"}),
            json!({"pull_request": "acme/a pi#3"}),
        ];
        for value in bad {
            let when: WakeWhen = serde_json::from_value(value.clone()).unwrap();
            assert!(when.validated().is_err(), "{value}");
        }
    }

    #[test]
    fn a_schedule_script_wakes_on_output_and_on_failure() {
        let check = WakeCheck::for_schedule(Some(("scan".into(), None)), None, None)
            .unwrap()
            .unwrap();
        let script = check.script.unwrap();
        assert!(script.wake_agent_on_output && script.wake_agent_on_failure);
        assert_eq!(WakeCheck::for_schedule(None, None, None), Ok(None));
        assert!(WakeCheck::for_schedule(Some(("Bad Name".into(), None)), None, None).is_err());
        assert!(
            WakeCheck::for_schedule(Some(("scan".into(), Some(json!([])))), None, None).is_err()
        );
        let when = WakeWhen {
            pull_request: Some("acme/api#1".into()),
            ..WakeWhen::default()
        };
        assert!(WakeCheck::for_schedule(Some(("scan".into(), None)), Some(when), None).is_err());
    }

    #[test]
    fn client_metadata_cannot_carry_a_check() {
        let check = WakeCheck {
            wake_if: Some(WakeIf {
                question: "Urgent?".into(),
                threshold: 0.7,
            }),
            ..WakeCheck::default()
        };
        let mut metadata = Some(std::collections::HashMap::from([(
            WAKE_CHECK_METADATA_KEY.to_string(),
            serde_json::to_value(&check).unwrap(),
        )]));
        assert_eq!(WakeCheck::from_metadata(metadata.as_ref()), Some(check));
        crate::runtime::message::strip_reserved_message_metadata(&mut metadata);
        assert_eq!(metadata, None);
    }
}
