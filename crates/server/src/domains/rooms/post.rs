//! Room posting with participant-scoped retries and durable dispatch.
use super::commands::clean_text;
use super::queries::{self as q, RoomView};
use super::rules;
use super::types::*;
use super::wake::{RelevanceRun, Waker, wake_agents};
use crate::domains::common::*;
use crate::storage::CreateRoomMessageRow;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct PostRoomMessage {
    pub room_id: String,
    /// Markdown. `@handle` mentions a member; mentioning an agent wakes it.
    pub text: String,
    /// Reply in the thread of this message (replies are one level deep: a
    /// reply to a reply lands in the same thread).
    pub reply_to: Option<String>,
    /// Post as this member (org admins: a builder's product posting for a
    /// guest or an outside agent).
    pub as_member: Option<String>,
}

#[command(
    name = "post_room_message",
    category = "rooms",
    description = "Post a message in a room, at the top level or as a reply. Returns the message and the agents it woke.",
    method = "POST",
    path = "/v1/platform/rooms/{room_id}/messages",
    policy = super::ROOM_ACCESS,
    cli = CliRoute::new(&["rooms", "messages"], "post").with_examples(&[CliExample::new("Ask an agent in the room to look at something", "everruns rooms messages post --room-id room_01h9 --text '@triage can you look at ticket 4521?'")]),
    http = plain,
)]
impl Command for PostRoomMessage {
    type Output = PostRoomMessageResponse;

    async fn execute(self, ctx: &Ctx) -> Result<PostRoomMessageResponse, CommandError> {
        self.execute_idempotent(ctx, None).await
    }
}
impl PostRoomMessage {
    /// The source reference is server-owned and names the authenticated
    /// Application participant; clients cannot select another author's key.
    pub(crate) async fn execute_idempotent(
        self,
        ctx: &Ctx,
        source_ref: Option<String>,
    ) -> Result<PostRoomMessageResponse, CommandError> {
        let room = q::load_room(ctx, &self.room_id).await?;
        q::require_open(&room)?;
        let text = clean_text(&self.text)?;
        let author = q::acting_member(ctx, &room, self.as_member.as_deref(), true).await?;
        let mut parent_hops = 0;
        let thread_id = match self.reply_to.as_deref() {
            Some(raw) => {
                let parent = ctx
                    .db
                    .get_room_message(room.id, q::parse_message_id(raw)?)
                    .await?
                    .ok_or_else(|| CommandError::not_found("Message"))?;
                parent_hops = parent.hops;
                Some(parent.thread_id.unwrap_or(parent.id))
            }
            None => None,
        };
        let view = RoomView::load(&ctx.db, room).await?;
        if let Some(reference) = &source_ref {
            // Serialize equal retries, including concurrent requests.
            sqlx::query("SELECT id FROM rooms WHERE id=$1 FOR UPDATE")
                .bind(view.room.id.uuid())
                .execute(ctx.db.database().tx_pool())
                .await
                .map_err(anyhow::Error::from)?;
            let old: Option<crate::storage::RoomMessageRow> =
                sqlx::query_as("SELECT * FROM room_messages WHERE room_id=$1 AND source_ref=$2")
                    .bind(view.room.id.uuid())
                    .bind(reference)
                    .fetch_optional(ctx.db.database().tx_pool())
                    .await
                    .map_err(anyhow::Error::from)?;
            if let Some(old) = old {
                if old.text != text
                    || old.thread_id != thread_id
                    || old.author_member_id != Some(author.id)
                {
                    return Err(CommandError::conflict(
                        "Idempotency key was used for a different post",
                    ));
                }
                return Ok(PostRoomMessageResponse {
                    message: view.render_one(&ctx.db, &old).await?,
                    woke: vec![],
                });
            }
        }
        if source_ref.is_some() && (author.kind == "agent" || author.kind == "outside_agent") {
            let count = ctx
                .db
                .count_room_agent_posts_since(
                    view.room.id,
                    None,
                    chrono::Utc::now() - chrono::Duration::hours(1),
                )
                .await?;
            if count >= rules::LoopLimits::from_settings(&view.room.settings).max_agent_posts_hour {
                return Err(CommandError::rate_limited(
                    "Room automated posting limit reached",
                ));
            }
        }
        let hops = if author.kind == "agent" || author.kind == "outside_agent" {
            parent_hops.saturating_add(1)
        } else {
            0
        };
        let row = ctx
            .db
            .post_room_message(CreateRoomMessageRow {
                room_id: view.room.id,
                org_id: view.room.org_id,
                author_member_id: Some(author.id),
                thread_id,
                parts: json!([{ "type": "text", "text": text }]),
                mentions: view.mentions_in(&text),
                text,
                hops,
                session_id: None,
                source_ref,
            })
            .await?
            .ok_or_else(|| CommandError::internal(anyhow::anyhow!("message was not stored")))?;
        // Your own post is read.
        ctx.db
            .mark_room_read(
                view.room.id,
                author.id,
                row.thread_id.map_or(view.room.id.uuid(), |id| id.uuid()),
                row.created_at,
            )
            .await?;
        if let Some(models) = ctx
            .relevance
            .as_ref()
            .and_then(|checker| checker.fallback.clone())
        {
            super::memory::spawn_extraction(ctx.db.clone(), models, view.room.clone(), row.clone());
        }
        let woke = if super::dispatch::is_application_room(&ctx.db, view.room.id).await? {
            Vec::new()
        } else {
            match (&ctx.session_service, &ctx.message_service) {
                (Some(sessions), Some(messages)) => {
                    wake_agents(
                        &Waker {
                            db: &ctx.db,
                            sessions,
                            messages,
                            relevance: ctx.relevance.clone().map(|checker| RelevanceRun {
                                checker,
                                sessions: sessions.clone(),
                                messages: messages.clone(),
                            }),
                        },
                        &view,
                        &row,
                    )
                    .await?
                }
                _ => Vec::new(),
            }
        };
        Ok(PostRoomMessageResponse {
            message: view.render_one(&ctx.db, &row).await?,
            woke,
        })
    }
}
