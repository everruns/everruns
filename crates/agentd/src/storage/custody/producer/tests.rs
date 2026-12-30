use super::*;

#[tokio::test]
async fn queued_encoding_has_backpressure_and_cancelled_waiters_return_their_slots() {
    use std::sync::Arc;
    use tokio::sync::Semaphore;
    let slots = Arc::new(Semaphore::new(2));
    // KiB units; small actual encoding with the same metadata reservation.
    // This is quota lifecycle qualification, not a production RSS claim.
    let bytes = Arc::new(Semaphore::new(128));
    let command = || Command::FeedAcked { through: (7, 0) };
    let first = encode_reserved(command(), slots.clone(), bytes.clone())
        .await
        .unwrap();
    assert!(bytes.available_permits() < 65);
    let (prepared, slot) = encode_owned(command(), slots.clone()).await.unwrap();
    assert_eq!(slots.available_permits(), 1);
    let mut blocked = Box::pin(reserve_owned(prepared, slot, bytes.clone()));
    assert!(
        futures::poll!(&mut blocked).is_pending(),
        "the actual completed encoding must wait for byte capacity"
    );
    drop(blocked); // cancellation after encoding, while queued capacity is full
    assert_eq!(slots.available_permits(), 2);
    drop(first);
    assert_eq!(bytes.available_permits(), 128);
    let recovered = encode_reserved(command(), slots.clone(), bytes.clone())
        .await
        .unwrap();
    drop(recovered);
    assert_eq!(slots.available_permits(), 2);
    assert_eq!(bytes.available_permits(), 128);
}

#[test]
fn limited_encoder_does_not_double_a_large_allocation_past_its_body_limit() {
    use std::io::Write;
    let mut output = super::super::command::Limited {
        bytes: Vec::new(),
        limit: 64,
    };
    output.write_all(&[b'x'; 40]).unwrap();
    output.write_all(&[b'y'; 20]).unwrap();
    assert_eq!(output.bytes.len(), 60);
    assert!(output.bytes.capacity() <= 64);
    assert!(output.write_all(&[b'z'; 5]).is_err());
    assert_eq!(
        output.bytes.len(),
        60,
        "refusal cannot append a partial over-budget body"
    );
}
