---
type: Test Case
title: "TC001: Edit Agent Tags"
description: "Verifies that agent tags are edited as individual chips instead of a raw comma-separated field."
tags:
  - everruns
  - test-case
  - ui
  - tag-editor
---
# TC001: Edit Agent Tags

## Description

Verifies that agent tags are edited as individual chips instead of a raw comma-separated
field. Harnesses are read-only presets without an edit page, so they are out of scope.

## Preconditions

- Development stack is running.
- At least one editable agent exists.

## Test Data

| Field | Value |
|---|---|
| First tag | `support` |
| Pasted tags | `demo, customer-facing` |

## Steps

1. Open an editable agent and select Edit.
2. Enter the first tag and press Enter.
3. Confirm the tag appears as a removable chip and the text input clears.
4. Paste the comma-separated tags and confirm each value appears as its own chip.
5. Remove one chip and confirm the remaining chips are unchanged.
6. Save, reopen the agent editor, and confirm the remaining tags persist as chips.
7. Open an archived agent and confirm its tags cannot be changed.

## Expected Result

- Tags are displayed as individual chips with accessible remove controls.
- Enter and comma commit a typed tag; comma-separated paste creates multiple tags.
- Duplicate and empty tags are not added.
- Backspace from an empty input removes the final chip.
- Saved agent tags persist and render as chips when reopened.
- An archived agent shows its tags as plain badges without the tag editor.
