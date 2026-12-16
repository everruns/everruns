//! ATIF-v1.7 export from a Framework session's durable event history.
//!
//! Stability: alpha — may change without a major bump; see [`crate::stability`].
//!
//! Pass the ordered events read with [`Session::events_after`](crate::Session::events_after)
//! or [`Session::event_page`](crate::Session::event_page). Conversion performs no IO;
//! the application controls access to the history and its resource limits.
//! Image and child-session references retain the shared converter's platform routes.
//! Advanced hosts with raw runtime events use `everruns_core::atif` directly.
//!
//! ```
//! use everruns::atif::{AtifOptions, build_trajectory};
//!
//! async fn export(session: &everruns::Session) -> Result<String, Box<dyn std::error::Error>> {
//!     let events = session.events_after(0).await?;
//!     let exported = build_trajectory(
//!         Some(&session.id()), &events, Default::default(), AtifOptions::default(),
//!     )?;
//!     Ok(exported.document.to_string())
//! }
//! ```

use crate::SessionEvent;
use everruns_core::events::Event;
use serde_json::{Map, Value};

pub use everruns_core::atif::{ATIF_SCHEMA_VERSION, AtifOptions, BuiltTrajectory};

/// Convert ordered session history to a scrubbed ATIF trajectory.
///
/// Content redaction is optional; credential scrubbing is always applied.
/// Returns an error if a canonical event envelope cannot be decoded.
pub fn build_trajectory(
    session_id: Option<&str>,
    events: &[SessionEvent],
    root_extra: Map<String, Value>,
    options: AtifOptions,
) -> Result<BuiltTrajectory, serde_json::Error> {
    // The reviewed application projection omits runtime details that ATIF needs
    // (usage, tool results, turn facts). Fold the canonical envelopes instead.
    let events: Vec<Event> = events
        .iter()
        .map(|event| serde_json::from_value(event.canonical_json().clone()))
        .collect::<Result<_, _>>()?;
    Ok(everruns_core::atif::build_trajectory(
        session_id, &events, root_extra, options,
    ))
}
