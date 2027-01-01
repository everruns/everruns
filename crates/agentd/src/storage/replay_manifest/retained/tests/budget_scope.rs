//! A whole replay may contain many individually bounded manifests. The codec's
//! one-manifest ceiling must not silently become a whole-window ceiling.
use super::*;
#[test]
fn whole_replay_page_budget_is_independent_of_one_manifest_ceiling() {
    let mut limits = budget();
    limits.pages = super::super::super::MAX_PAGES + 1;
    let mut replay = Replay::new(0, Default::default(), limits).unwrap();
    for index in 1..=2 {
        replay
            .push(&row(
                index,
                Command::Import {
                    session: SessionId::new(),
                    image: Box::new(image(1)),
                },
            ))
            .unwrap();
    }
    assert_eq!(replay.finish(2).unwrap().len(), 2);
    assert!(
        crate::storage::replay_manifest::encode_state(
            &ShardState::default(),
            std::io::sink(),
            crate::storage::replay_manifest::Limits {
                pages: super::super::super::MAX_PAGES + 1
            }
        )
        .is_err(),
        "the individual manifest format ceiling must stay unchanged"
    );
}
#[test]
fn finite_whole_operation_page_budget_still_refuses_partial_results() {
    let mut limits = budget();
    limits.pages = 1;
    let mut replay = Replay::new(0, Default::default(), limits).unwrap();
    replay
        .push(&row(
            1,
            Command::Import {
                session: SessionId::new(),
                image: Box::new(image(1)),
            },
        ))
        .unwrap();
    assert!(
        replay
            .push(&row(
                2,
                Command::Import {
                    session: SessionId::new(),
                    image: Box::new(image(1))
                }
            ))
            .is_err()
    );
    assert!(replay.finish(2).is_err());
}

#[test]
fn replay_still_rejects_an_unbounded_aggregate_page_profile() {
    let mut limits = budget();
    limits.pages = super::super::MAX_REPLAY_PAGES + 1;
    assert!(Replay::new(0, Default::default(), limits).is_err());
}
