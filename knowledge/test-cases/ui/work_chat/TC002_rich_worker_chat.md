---
type: Test Case
title: "TC002: Work Chat - Rich results and conversation controls"
description: Verify structured widgets, per-turn activity, artifacts, consumer history and revocable read-only links.
---
# TC002: Work Chat - Rich results and conversation controls

## Description

Verify rich conversation controls and recovery through slow initial selection,
failed first sends and delayed attachment preparation.

## Preconditions

Publish a multi-chat Work Chat channel with workspace tools and OpenUI/A2UI
capabilities. Configure the Agent's model. Use two authenticated consumers.
Keep the existing consumer-isolation case as the authentication prerequisite.

## Test Data

| Fixture | Purpose |
| --- | --- |
| Two authenticated consumers | Conversation and share access isolation |
| Empty history and delayed history response | First-send and initial selection recovery |
| Small CSV attachments and a rejected message request | Draft/file retention and safe Retry |

## Steps

1. Create two conversations. Ask for a chart and a tabbed report. Verify charts
   and tabs render inline, the message copy action works, and each reply has its
   own work log. A malformed widget must retain readable source.
2. Trigger a widget message action. Verify it reaches the current conversation
   through the consumer API; a generated unsafe URL must not execute.
3. Attach multiple files by selection, paste and drop. Verify three files totaling
   at most 4 MB are accepted and larger batches are refused before sending.
4. Open Markdown, CSV, an image and HTML in Workspace. Filter CSV rows, download
   a text file, switch to source editing, and verify stale edits still conflict.
   Verify HTML scripts and external requests remain blocked.
5. Search, rename, pin and archive a conversation. Reload, find it under archived
   history, reopen and send. Another consumer must not read or mutate it. The
   permanent main conversation in single mode must retain its lifecycle.
6. Adjust reasoning effort where available. Verify the Agent's model remains
   publisher-owned and a consumer request cannot override it. Other execution
   channel types retain their model policy.
7. Publish a read-only link. Open it signed out. Verify messages/widgets render,
   with no composer, workspace, pending approvals or message actions. Revoke the
   link and confirm it fails. Unpublishing the channel also removes access.
8. Delay the initial history response. Verify the composer waits for its target
   conversation before accepting text, then becomes editable without losing it.
9. With empty history, attach files and fail the first send while file preparation
   is delayed. Verify text and files remain for Retry. Type a newer draft during
   preparation, reload after the failure, and verify Retry retains the original
   body and key while keeping the newer unsent text.

## Expected Result

The channel provides the worker interface using existing execution services.
Rich output preserves consumer, workspace, approval and public-share boundaries.
Rendering fixtures do not establish real identity-provider or Agent execution.
