use super::*;
use channelkit::UiBlock;

fn plain(text: &str) -> String {
    text.to_owned()
}

const REPORT: &str = r#"Daily report below.

```a2ui
{"type":"Card","children":[
  {"type":"Heading","props":{"text":"🟡 Daily report · Sat, Nov 28","level":1}},
  {"type":"Text","props":{"text":"<@U0B2B53JJMC> 2 items need you","tone":"muted"}},
  {"type":"List","children":[
    {"type":"ListItem","props":{"title":"Shipped","value":"2"}},
    {"type":"ListItem","props":{"title":"Cost","value":"about $0.35"}}
  ]},
  {"type":"Separator"},
  {"type":"Table","props":{"columns":["Pull request","What","Cost"],"rows":[
    ["[tuika#197](https://github.com/everruns/tuika/pull/197)","php 0.25.2","$0.08"],
    ["[tuika#198](https://github.com/everruns/tuika/pull/198)","c-sharp 0.24.0",0.27]
  ]}},
  {"type":"Callout","props":{"title":"1 · everruns#5702","text":"Needs 39 workflow pins.","variant":"warning"}},
  {"type":"ButtonGroup","children":[
    {"type":"Button","props":{"label":"Merge as is","variant":"primary","action":{"type":"message","text":"Merge everruns#5702 as is and pin in a follow-up"}}},
    {"type":"Button","props":{"label":"Leave to nightly","variant":"secondary","action":{"type":"message","text":"Leave to nightly"}}},
    {"type":"Button","props":{"label":"Open PR","action":{"type":"open_url","url":"https://github.com/everruns/everruns/pull/5702"}}},
    {"type":"Button","props":{"label":"Insecure","action":{"type":"open_url","url":"http://example.com"}}},
    {"type":"Button","props":{"label":"Decorative"}}
  ]},
  {"type":"Stack","props":{"direction":"row"},"children":[
    {"type":"Badge","props":{"label":"main 🔴"}},
    {"type":"Badge","props":{"label":"nightly 🟢"}}
  ]}
]}
```

Thanks."#;

#[test]
fn report_tree_maps_to_rich_blocks() {
    let ui = rich_message(REPORT, Some("session_1"), &plain).unwrap();
    let kinds = ui
        .blocks
        .iter()
        .map(|b| match b {
            UiBlock::Heading(_) => "heading",
            UiBlock::Text(_) => "text",
            UiBlock::Context(_) => "context",
            UiBlock::Fields(_) => "fields",
            UiBlock::Table(_) => "table",
            UiBlock::Divider => "divider",
            UiBlock::Image { .. } => "image",
            UiBlock::Actions(_) => "actions",
        })
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        [
            "text", "heading", "context", "fields", "divider", "table", "text", "actions",
            "context", "text"
        ]
    );
    let UiBlock::Table(table) = &ui.blocks[5] else {
        panic!()
    };
    assert_eq!(table.columns[2].align, Align::Right);
    assert_eq!(table.columns[0].align, Align::Left);
    assert_eq!(table.rows[1][2], "0.27");
    assert!(
        matches!(&ui.blocks[6], UiBlock::Text(t) if t == "⚠️ **1 · everruns#5702**\nNeeds 39 workflow pins.")
    );
    let UiBlock::Actions(buttons) = &ui.blocks[7] else {
        panic!()
    };
    // Insecure links and decorative buttons are dropped.
    assert_eq!(buttons.len(), 3);
    assert_eq!(buttons[0].id, "ui:1");
    assert!(buttons[0].primary);
    assert_eq!(
        buttons[0].confirm.as_deref(),
        Some("Merge everruns#5702 as is and pin in a follow-up")
    );
    let binding: UiActionBinding =
        serde_json::from_str(buttons[0].value.as_deref().unwrap()).unwrap();
    assert_eq!(binding.session_id, "session_1");
    assert_eq!(
        binding.text,
        "Merge everruns#5702 as is and pin in a follow-up"
    );
    // Same text as the label needs no confirmation.
    assert_eq!(buttons[1].confirm, None);
    assert!(!buttons[1].primary);
    assert_eq!(
        buttons[2].url.as_deref(),
        Some("https://github.com/everruns/everruns/pull/5702")
    );
    assert!(matches!(&ui.blocks[8], UiBlock::Context(t) if t == "main 🔴 · nightly 🟢"));
    assert!(ui.fallback.contains("| Pull request | What | Cost |"));
}

#[test]
fn without_a_session_message_buttons_are_not_interactive() {
    let ui = rich_message(REPORT, None, &plain).unwrap();
    let UiBlock::Actions(buttons) = &ui.blocks[7] else {
        panic!()
    };
    assert_eq!(buttons.len(), 1);
    assert!(buttons[0].url.is_some());
}

#[test]
fn plain_or_broken_replies_keep_the_markdown_path() {
    assert!(rich_message("just **markdown**", Some("s"), &plain).is_none());
    assert!(rich_message("```a2ui\n{\"type\":\"Text\"\n```", Some("s"), &plain).is_none());
    assert!(
        rich_message(
            "```a2ui\n{\"type\":\"Text\",\"props\":{\"text\":\"x\"}}",
            Some("s"),
            &plain
        )
        .is_none()
    );
    assert!(rich_message("```a2ui\n[1]\n```", Some("s"), &plain).is_none());
    // A tree with nothing drawable has no message to send.
    assert!(rich_message("```a2ui\n{\"type\":\"Card\"}\n```", Some("s"), &plain).is_none());
}

#[test]
fn every_agent_string_is_neutralized() {
    let text = "<!here> before\n```a2ui\n{\"type\":\"Card\",\"children\":[{\"type\":\"Heading\",\"props\":{\"text\":\"<!channel> hi\"}},{\"type\":\"Table\",\"props\":{\"columns\":[\"<!here>\"],\"rows\":[[\"<!everyone>\"]]}}]}\n```";
    let ui = rich_message(text, None, &|t: &str| t.replace("<!", "&lt;!")).unwrap();
    assert!(!format!("{:?}", ui.blocks).contains("<!"));
}

#[test]
fn other_components_degrade_readably() {
    let text = r#"```a2ui
{"type":"Card","children":[
  {"type":"Heading","props":{"text":"Small","level":3}},
  {"type":"Text","props":{"text":"plain"}},
  {"type":"Badge","props":{"label":"beta"}},
  {"type":"Image","props":{"src":"https://example.com/a.png","caption":"A chart"}},
  {"type":"Image","props":{"src":"http://example.com/a.png"}},
  {"type":"CodeBlock","props":{"code":"let a = 1;","language":"rust"}},
  {"type":"List","props":{"ordered":true},"children":[
    {"type":"ListItem","props":{"title":"One","description":"first"}},
    {"type":"ListItem","props":{"title":"Two","value":"2"}}
  ]},
  {"type":"Form","children":[{"type":"TextField","props":{"name":"n","label":"Name"}}]},
  {"type":"Callout","props":{"text":"Just text","variant":"success"}},
  {"type":"Mystery","children":[{"type":"Text","props":{"text":"inside"}}]}
]}
```"#;
    let ui = rich_message(text, None, &plain).unwrap();
    let expected = vec![
        UiBlock::Text("**Small**".into()),
        UiBlock::Text("plain".into()),
        UiBlock::Context("beta".into()),
        UiBlock::Image {
            url: "https://example.com/a.png".into(),
            alt: "A chart".into(),
        },
        UiBlock::Context("A chart".into()),
        UiBlock::Text("```rust\nlet a = 1;\n```".into()),
        UiBlock::Text("1. One\n   first\n2. Two · 2".into()),
        UiBlock::Context("This form can be filled in from the Everruns session.".into()),
        UiBlock::Text("✅ Just text".into()),
        UiBlock::Text("inside".into()),
    ];
    assert_eq!(ui.blocks, expected);
}

#[test]
fn long_tables_say_what_they_left_out() {
    let rows = (0..120)
        .map(|i| format!("[\"{i}\"]"))
        .collect::<Vec<_>>()
        .join(",");
    let text = format!(
        "```a2ui\n{{\"type\":\"Table\",\"props\":{{\"columns\":[\"n\"],\"rows\":[{rows}]}}}}\n```"
    );
    let ui = rich_message(&text, None, &plain).unwrap();
    let UiBlock::Table(table) = &ui.blocks[0] else {
        panic!()
    };
    assert_eq!(table.rows.len(), 99);
    assert_eq!(
        ui.blocks[1],
        UiBlock::Context("21 more rows not shown".into())
    );
}

#[test]
fn fence_start_finds_the_first_fence_line() {
    assert_eq!(fence_start("a\n  ```a2ui\n{}"), Some(4));
    assert_eq!(fence_start("```json\n{}\n```"), None);
}

const REPORT_V1: &str = r#"# 🟡 Daily report · Sat, Nov 28
<@U0B2B53JJMC> 2 items need you.

```a2ui
{"version":"1.0","createSurface":{"surfaceId":"daily","catalogId":"copilotkit/standard@1","dataModel":{"prs":[{"name":"tuika#197","url":"https://github.com/everruns/tuika/pull/197","what":"php 0.25.2","cost":0.08},{"name":"tuika#198","url":"https://github.com/everruns/tuika/pull/198","what":"c-sharp 0.24.0","cost":0.27}],"shipped":2},"components":[{"id":"root","component":"Column","children":["facts","shipped","decide","actions","ci"]}]}}
{"version":"1.0","updateComponents":{"surfaceId":"daily","components":[{"id":"facts","component":"List","items":[{"label":"Shipped","value":{"@path":"/shipped"}},{"label":"Cost","value":"about $0.35"}]},{"id":"shipped","component":"Table","columns":["Pull request","What",{"label":"Cost","align":"end"}],"rows":[["[tuika#197](https://github.com/everruns/tuika/pull/197)","php 0.25.2","$0.08"],["[tuika#198](https://github.com/everruns/tuika/pull/198)","c-sharp 0.24.0","$0.27"]]},{"id":"decide","component":"Text","text":"**1 · everruns#5702** needs 39 workflow pins."}]}}
{"version":"1.0","updateComponents":{"surfaceId":"daily","components":[{"id":"actions","component":"Row","children":["merge","later","open"]},{"id":"merge","component":"Button","label":"Merge as is","variant":"primary","onClick":{"event":{"name":"merge","userMessage":"Merge everruns#5702 as is and pin in a follow-up"}}},{"id":"later","component":"Button","label":"Leave to nightly","onClick":{"event":{"name":"later","userMessage":"Leave to nightly"}}},{"id":"open","component":"Button","label":"Open PR","onClick":{"functionCall":{"@call":"openUrl","args":{"url":"https://github.com/everruns/everruns/pull/5702"}}}},{"id":"ci","component":"Row","children":["main","nightly"]},{"id":"main","component":"Badge","label":"main 🔴","color":"danger"},{"id":"nightly","component":"Badge","label":"nightly 🟢","color":"success"}]}}
```
"#;

fn kinds(ui: &channelkit::Ui) -> Vec<&'static str> {
    ui.blocks
        .iter()
        .map(|b| match b {
            UiBlock::Heading(_) => "heading",
            UiBlock::Text(_) => "text",
            UiBlock::Context(_) => "context",
            UiBlock::Fields(_) => "fields",
            UiBlock::Table(_) => "table",
            UiBlock::Divider => "divider",
            UiBlock::Image { .. } => "image",
            UiBlock::Actions(_) => "actions",
        })
        .collect()
}

#[test]
fn a2ui_1_0_surface_maps_to_rich_blocks() {
    let ui = rich_message(REPORT_V1, Some("session_1"), &plain).unwrap();
    assert_eq!(
        kinds(&ui),
        ["text", "fields", "table", "text", "actions", "context"]
    );
    let UiBlock::Fields(fields) = &ui.blocks[1] else {
        panic!()
    };
    // Bound values resolve against the data model.
    assert_eq!(fields[0].value, "2");
    let UiBlock::Table(table) = &ui.blocks[2] else {
        panic!()
    };
    assert_eq!(table.columns[2].title, "Cost");
    assert_eq!(table.columns[2].align, Align::Right);
    assert_eq!(table.columns[1].align, Align::Left);
    // Separate Button components in a Row share one actions row.
    let UiBlock::Actions(buttons) = &ui.blocks[4] else {
        panic!()
    };
    assert_eq!(buttons.len(), 3);
    assert!(buttons[0].primary);
    let binding: UiActionBinding =
        serde_json::from_str(buttons[0].value.as_deref().unwrap()).unwrap();
    assert_eq!(
        binding.text,
        "Merge everruns#5702 as is and pin in a follow-up"
    );
    assert_eq!(buttons[1].confirm, None);
    assert_eq!(
        buttons[2].url.as_deref(),
        Some("https://github.com/everruns/everruns/pull/5702")
    );
    assert_eq!(
        ui.blocks[5],
        UiBlock::Context("main 🔴 · nightly 🟢".into())
    );
}

#[test]
fn a2ui_1_0_templates_data_updates_and_charts() {
    let text = r#"```a2ui
{"version":"1.0","createSurface":{"surfaceId":"s","dataModel":{"items":[{"name":"a","n":1},{"name":"b","n":2}],"spend":[{"day":"Mon","usd":1.5},{"day":"Tue","usd":2}]},"components":[{"id":"root","component":"Column","children":["list","chart","total","gone","follow"]}]}}
{"version":"1.0","updateComponents":{"surfaceId":"s","components":[{"id":"list","component":"List","children":{"componentId":"row","path":"/items"}},{"id":"row","component":"ListItem","label":{"@call":"formatString","args":{"value":"${name} #${n}"}},"value":{"@call":"@index","args":{"offset":1}}},{"id":"chart","component":"Chart","title":"Spend","data":{"@path":"/spend"},"xKey":"day","series":[{"key":"usd","label":"USD"}]},{"id":"total","component":"Caption","text":{"@call":"formatCurrency","args":{"value":{"@path":"/total"},"currency":"USD"}}},{"id":"gone","component":"Text","text":{"@call":"calc","args":{"expression":"1+1"}}},{"id":"follow","component":"FollowUp","items":["Show details",{"label":"Retry","message":"Retry the failed run"}]}]}}
{"version":"1.0","updateDataModel":{"surfaceId":"s","path":"/total","value":1234.5}}
```"#;
    let ui = rich_message(text, Some("s1"), &plain).unwrap();
    assert_eq!(
        ui.blocks,
        vec![
            UiBlock::Fields(vec![
                UiField {
                    label: "a #1".into(),
                    value: "1".into()
                },
                UiField {
                    label: "b #2".into(),
                    value: "2".into()
                },
            ]),
            UiBlock::Text("**Spend**".into()),
            UiBlock::Table(channelkit::UiTable {
                columns: vec![
                    channelkit::UiColumn {
                        title: "day".into(),
                        align: Align::Left
                    },
                    channelkit::UiColumn {
                        title: "USD".into(),
                        align: Align::Right
                    },
                ],
                rows: vec![
                    vec!["Mon".into(), "1.5".into()],
                    vec!["Tue".into(), "2".into()]
                ],
            }),
            UiBlock::Context("$1,234.50".into()),
            UiBlock::Actions(vec![
                channelkit::UiButton {
                    id: "ui:1".into(),
                    label: "Show details".into(),
                    value: Some(r#"{"session_id":"s1","text":"Show details"}"#.into()),
                    url: None,
                    primary: false,
                    confirm: None,
                },
                channelkit::UiButton {
                    id: "ui:2".into(),
                    label: "Retry".into(),
                    value: Some(r#"{"session_id":"s1","text":"Retry the failed run"}"#.into()),
                    url: None,
                    primary: false,
                    confirm: Some("Retry the failed run".into()),
                },
            ]),
        ]
    );
}

#[test]
fn a2ui_1_0_deleted_surfaces_and_bad_lines() {
    let deleted = "intro\n```a2ui\n{\"version\":\"1.0\",\"createSurface\":{\"surfaceId\":\"x\",\"components\":[{\"id\":\"root\",\"component\":\"Badge\",\"label\":\"hi\"}]}}\n{\"version\":\"1.0\",\"deleteSurface\":{\"surfaceId\":\"x\"}}\n```";
    let ui = rich_message(deleted, None, &plain).unwrap();
    assert_eq!(ui.blocks, vec![UiBlock::Text("intro".into())]);
    // One broken line keeps the whole reply on the Markdown path.
    let broken = "```a2ui\n{\"version\":\"1.0\",\"createSurface\":{\"surfaceId\":\"x\"}}\n{\"version\":\n```";
    assert!(rich_message(broken, None, &plain).is_none());
    // A cycle or self-reference stops at the depth limit instead of looping.
    let cycle = "```a2ui\n{\"version\":\"1.0\",\"createSurface\":{\"surfaceId\":\"c\",\"components\":[{\"id\":\"root\",\"component\":\"Column\",\"children\":[\"root\",\"b\"]},{\"id\":\"b\",\"component\":\"Badge\",\"label\":\"ok\"}]}}\n```";
    let ui = rich_message(cycle, None, &plain).unwrap();
    assert!(
        ui.blocks
            .iter()
            .all(|b| *b == UiBlock::Context("ok".into()))
    );
}

/// The `slack-cards` skill the Slack capability gives agents teaches one
/// example card; it must keep rendering as native blocks, or agents copy a
/// shape that falls back to plain text.
#[test]
fn the_slack_cards_skill_example_renders_as_one_card() {
    const SKILL: &str = include_str!("../../capabilities/src/capabilities/slack/cards.md");
    let start = SKILL.find("```a2ui").expect("skill has an a2ui example");
    let end = start + SKILL[start..].find("\n```\n").expect("fence closes") + 5;
    let message = format!(
        "**Weekly report · Dec 14-18**\nShipped 17, one blocked.\n\n{}",
        &SKILL[start..end]
    );
    let ui = rich_message(&message, Some("session_1"), &plain).unwrap();
    assert_eq!(kinds(&ui), ["text", "fields", "table", "context"]);
}
