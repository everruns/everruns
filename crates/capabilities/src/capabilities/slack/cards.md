---
name: slack-cards
description: Write a report, count, summary, status update or decision with options as a native Slack card instead of a wall of text.
---

# Slack cards

Slack draws one `a2ui` code block in a `send_message` reply as a native card.
Use a card for any report, count, summary, status update, or decision with
options. Keep plain Markdown for conversation, a short answer, or a code
snippet.

## Shape

A card message is:

1. A `# ` heading line naming what it is (and the period, for a report).
2. One sentence with the headline: the answer, or who needs to act.
3. One fenced code block with the language `a2ui`, holding one A2UI 1.0
   `createSurface` operation on a single line.
4. Optionally one or two Markdown lines after the block.

## Components Slack draws

Build the surface only from these, starting from a root `Column`:

- `Column`, `Row`: layout. `children` lists component ids.
- `List` with `items` of `{label, value}`: headline numbers and facts.
- `Table` with `columns` (strings, or `{label, align: "end"}` for numbers) and
  `rows` of cells. Cells may hold Markdown links.
- `Text` with `text` (Markdown).
- `Badge` with `label` and `color` (`success`, `warning`, `danger`).
- `Button` with `label`, optional `variant: "primary"`, and `onClick`:
  - `{"event":{"name":"<id>","userMessage":"<full sentence>"}}`: a click
    arrives as a message from the person who clicked, carrying that sentence.
    Write the sentence so it stands on its own.
  - `{"functionCall":{"@call":"openUrl","args":{"url":"<https url>"}}}`:
    opens a link.
- `Divider`, `Image` (`url`, `alt`).
- `Chart` (`title`, `data`, `xKey`, `series`): Slack shows it as a table of
  its data. Slack has no charts, so never draw one as ASCII art or an image.

Forms, inputs and other components are dropped. Use buttons for choices.

## Example

```a2ui
{"version":"1.0","createSurface":{"surfaceId":"report","components":[{"id":"root","component":"Column","children":["facts","by_repo","ci"]},{"id":"facts","component":"List","items":[{"label":"Shipped","value":"17"},{"label":"Blocked","value":"1"}]},{"id":"by_repo","component":"Table","columns":["Repository",{"label":"Merged","align":"end"}],"rows":[["[everruns](https://github.com/everruns/everruns)","11"],["[bashkit](https://github.com/everruns/bashkit)","4"]]},{"id":"ci","component":"Row","children":["main"]},{"id":"main","component":"Badge","label":"main green","color":"success"}]}}
```

## Rules

- One card per message, and one `createSurface` per card.
- Keep the whole message under about 40 rows. Split a longer breakdown by
  week or by repository, or link to the full list.
- A trend goes in a `Table` (or a `Chart`) with one row per day or week.
- Ids are short and unique within the card.
- A report nobody asked for in this turn (a scheduled report, a digest) starts
  new talk: send it with `reply_to: "channel"` so it lands at the top of the
  channel, not in the thread the turn came from. An answer to a question stays
  in that question's thread.
