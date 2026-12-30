use super::*;

fn part(id: Uuid, seq: u32) -> Command {
    Command::Part {
        id,
        seq,
        total: 3,
        at_ms: 1,
        data: "{}".into(),
    }
}

#[test]
fn bounded_group_planning_preserves_order_and_does_not_admit_or_repeat_parents() {
    let root = tempfile::tempdir().unwrap();
    let catalog = Catalog::create(&root.path().join(".custody"))
        .unwrap()
        .scoped(0, 0);
    let mut gate = catalog.gate().unwrap();
    let a = gate
        .fixture_prepare([1; 32], ["packs/a".into(), "packs/b".into()], 1, 3)
        .unwrap();
    let b = gate
        .fixture_prepare([2; 32], ["packs/c".into(), "packs/d".into()], 1, 3)
        .unwrap();
    let c = gate
        .fixture_prepare([3; 32], ["packs/e".into()], 1, 3)
        .unwrap();
    let input = vec![
        part(a.id, 0),
        part(a.id, 1),
        part(b.id, 0),
        part(c.id, 0),
        part(b.id, 1),
    ];
    let expected = serde_json::to_vec(&input).unwrap();
    let groups = gate.partition(input, 3).unwrap();
    assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), [2, 3]);
    assert_eq!(
        serde_json::to_vec(&groups.into_iter().flatten().collect::<Vec<_>>()).unwrap(),
        expected
    );
    assert!(gate.partition(vec![part(a.id, 0)], 1).is_err());
    for id in [a.id, b.id, c.id] {
        assert_eq!(gate.phase(id).unwrap(), Some(Phase::Prepared));
    }
}
