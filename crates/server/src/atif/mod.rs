// Server-specific eval provenance and ATIF import. Pure trajectory conversion
// is shared with embedded hosts in everruns_core::atif.
use crate::domains::evals::record::{EvalCaseResult, EvalRun};
use everruns_core::events::Event;
use everruns_core::message::RuntimeMessage;
use serde_json::{Map, Value, json};

pub use everruns_core::atif::{
    ATIF_EXPORT_MAX_BYTES, ATIF_SCHEMA_VERSION, AtifOptions, BuiltTrajectory, CursorError,
    SegmentedTrajectory, build_segment, build_trajectory, decode_segment_cursor,
};

/// Build one dataset NDJSON record for an eval case: a complete ATIF
/// trajectory with reward and case identity in root `extra`.
///
/// Folds the raw event log. Used by the whole-session export path; the eval
/// **dataset** export uses [`build_case_record_from_messages`] instead so its
/// rows reflect the compaction model view.
pub fn build_case_record(
    run: &EvalRun,
    result: &EvalCaseResult,
    events: &[Event],
    options: AtifOptions,
) -> Value {
    let (extra, session_id) = case_extra(run, result);
    build_trajectory(session_id.as_deref(), events, extra, options).document
}

/// Build one dataset NDJSON record from the case's **model-view** messages
/// (post-compaction masking) rather than the raw event log, so training rows
/// match what the model actually saw. Reward and case identity go in root `extra`, same as
/// [`build_case_record`].
///
/// Model-view messages carry no per-step token usage or turn boundaries, so
/// steps have no `metrics` and there is no `extra.turns`; case-level token
/// totals from the result are surfaced in `final_metrics` instead.
pub fn build_case_record_from_messages(
    run: &EvalRun,
    result: &EvalCaseResult,
    messages: &[RuntimeMessage],
    options: AtifOptions,
) -> Value {
    let (extra, session_id) = case_extra(run, result);
    let mut built = everruns_core::atif::build_trajectory_from_messages(
        session_id.as_deref(),
        messages,
        extra,
        options,
    );
    let total_steps = built.document["steps"].as_array().map_or(0, Vec::len);
    built.document["final_metrics"] = case_final_metrics(result, total_steps);
    built.document
}

/// Reward + case-identity `extra` shared by both dataset record builders, plus
/// the case session id (as the ATIF root `session_id`).
fn case_extra(run: &EvalRun, result: &EvalCaseResult) -> (Map<String, Value>, Option<String>) {
    let mut extra = Map::new();
    extra.insert(
        "reward".to_string(),
        crate::domains::evals::dataset::reward(result),
    );
    extra.insert(
        "source_key".to_string(),
        json!(crate::domains::evals::dataset::source_key(run, result)),
    );
    extra.insert("eval_run_id".to_string(), json!(run.public_id.to_string()));
    extra.insert(
        "case_id".to_string(),
        json!(result.eval_case_id.to_string()),
    );
    extra.insert("case_name".to_string(), json!(result.case_name));
    (extra, result.session_id.map(|s| s.to_string()))
}

/// Case-level `final_metrics` for the model-view fold. Messages carry no
/// per-step usage, so token totals come from the case result (the same source
/// the `trajectory` format's `metadata` uses).
fn case_final_metrics(result: &EvalCaseResult, total_steps: usize) -> Value {
    let mut m = Map::new();
    if let Some(t) = result.input_tokens {
        m.insert("total_prompt_tokens".to_string(), json!(t));
    }
    if let Some(t) = result.output_tokens {
        m.insert("total_completion_tokens".to_string(), json!(t));
    }
    m.insert("total_steps".to_string(), json!(total_steps));
    Value::Object(m)
}

mod import;
pub use import::{
    AtifCaseDraft, MAX_IMPORT_BYTES, MAX_IMPORT_TRAJECTORIES, parse_import_body,
    trajectory_to_case_draft,
};

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests;
