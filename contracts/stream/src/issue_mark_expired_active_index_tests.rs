//! Issue — active-stream index consistency after mark_expired
//!
//! The contract exposes two views of active streams for a sender:
//!   • `get_active_streams_by_sender`     — returns full Stream structs
//!   • `get_active_stream_ids_by_sender`  — returns IDs from the on-chain
//!                                          active index (doc comment: "using
//!                                          the on-chain active index")
//!
//! These two views are maintained independently and must stay consistent.
//! The `cancel_stream` path is well-covered elsewhere; this module focuses
//! exclusively on the `mark_expired` path, which is a distinct code path.
//!
//! Tests
//! ─────
//! 1. After `mark_expired`, the stream ID is absent from both views.
//! 2. The active count reported by both views agrees (zero) after expiry.
//! 3. Other streams belonging to the same sender are unaffected.
//! 4. Marking multiple streams expired keeps both views consistent after each step.
//! 5. mark_expired on a stream that was paused (removed from index at pause-time)
//!    leaves both views empty.

#[cfg(test)]
use super::*;
#[cfg(test)]
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env, String,
};

// ── helpers ───────────────────────────────────────────────────────────────────

#[cfg(test)]
struct TestEnv {
    env: Env,
    contract_id: Address,
    token_id: Address,
    admin: Address,
    sender: Address,
    recipient: Address,
}

#[cfg(test)]
fn setup() -> TestEnv {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();
    env.ledger().set_timestamp(0);

    let contract_id = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token_id = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    let admin = Address::generate(&env);
    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);

    StellarAssetClient::new(&env, &token_id).mint(&sender, &100_000_000);

    let c = SoroStreamContractClient::new(&env, &contract_id);
    c.initialize(&admin, &String::from_str(&env, "1.0.0"));
    c.add_token_to_whitelist(&admin, &token_id);
    c.set_min_duration(&admin, &0u64);

    TestEnv { env, contract_id, token_id, admin, sender, recipient }
}

#[cfg(test)]
fn client(t: &TestEnv) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&t.env, &t.contract_id)
}

#[cfg(test)]
fn params(nonce: u64) -> CreateStreamParams {
    CreateStreamParams {
        cliff_seconds: 0,
        nonce,
        renew_count: None,
        recurrence: None,
        lock_until: 0,
        allow_recipient_termination: false,
        non_transferable: false,
        holdback_amount: 0,
        withdrawal_steps: None,
        min_withdrawal_amount: None,
        sponsor: None,
        requires_recipient_approval: false,
        priority: None,
        tags: None,
        metadata_uri: None,
    }
}

/// Assert that both active views agree on the set of IDs they contain.
/// Returns the ID list from `get_active_stream_ids_by_sender`.
#[cfg(test)]
fn assert_active_views_consistent(
    c: &SoroStreamContractClient<'_>,
    sender: &Address,
) -> soroban_sdk::Vec<u64> {
    let ids   = c.get_active_stream_ids_by_sender(sender);
    let structs = c.get_active_streams_by_sender(sender);

    assert_eq!(
        ids.len(), structs.len(),
        "get_active_stream_ids_by_sender and get_active_streams_by_sender \
         must report the same count; ids={} structs={}",
        ids.len(), structs.len()
    );

    // Every ID in the index must correspond to an Active stream in the struct view.
    for id in ids.iter() {
        let found = structs.iter().any(|s| s.id == id);
        assert!(
            found,
            "stream ID {} is in the ID index but absent from the struct view",
            id
        );
    }

    ids
}

// ── Tests ─────────────────────────────────────────────────────────────────────

/// After `mark_expired` the stream is absent from both active views and the
/// stream's persisted status is `Expired`.
#[test]
#[cfg(test)]
fn test_mark_expired_removes_stream_from_both_active_views() {
    let t = setup();
    let c = client(&t);

    // Create a stream with 1_000 s duration.
    t.env.ledger().set_timestamp(0);
    let stream_id = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(0),
    );

    // Both views must agree while the stream is active.
    let ids_before = assert_active_views_consistent(&c, &t.sender);
    assert_eq!(ids_before.len(), 1, "one stream must be active before expiry");
    assert_eq!(ids_before.get(0).unwrap(), stream_id);

    // Advance past end_time and call mark_expired.
    t.env.ledger().set_timestamp(1_001);
    c.mark_expired(&stream_id);

    // Stream status must be Expired.
    assert_eq!(
        c.get_stream(&stream_id).status,
        StreamStatus::Expired,
        "stream status must be Expired after mark_expired"
    );

    // Both active views must now be empty and consistent.
    let ids_after = assert_active_views_consistent(&c, &t.sender);
    assert_eq!(
        ids_after.len(), 0,
        "expired stream must be absent from both active-stream views"
    );
}

/// mark_expired on one stream must not affect other active streams belonging
/// to the same sender — both views remain consistent and still contain the
/// surviving streams.
#[test]
#[cfg(test)]
fn test_mark_expired_does_not_affect_other_sender_streams() {
    let t = setup();
    let c = client(&t);

    t.env.ledger().set_timestamp(0);

    // Create three streams with the same sender; the first expires soonest.
    let stream_short = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &500, &500, &false, // end_time = 500
        &params(0),
    );
    let stream_mid = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false, // end_time = 1_000
        &params(1),
    );
    let stream_long = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &2_000, &2_000, &false, // end_time = 2_000
        &params(2),
    );

    // All three active.
    let ids_all = assert_active_views_consistent(&c, &t.sender);
    assert_eq!(ids_all.len(), 3);

    // Advance past stream_short's end and expire it.
    t.env.ledger().set_timestamp(600);
    c.mark_expired(&stream_short);

    // Now two remain active; both views must agree.
    let ids_after = assert_active_views_consistent(&c, &t.sender);
    assert_eq!(
        ids_after.len(), 2,
        "only two streams must remain in both active views after expiring one"
    );

    // The two surviving IDs must be stream_mid and stream_long.
    let has_mid  = ids_after.iter().any(|id| id == stream_mid);
    let has_long = ids_after.iter().any(|id| id == stream_long);
    assert!(has_mid,  "stream_mid must still be in the active index");
    assert!(has_long, "stream_long must still be in the active index");

    // The expired stream must be absent.
    let has_short = ids_after.iter().any(|id| id == stream_short);
    assert!(!has_short, "expired stream_short must not appear in either active view");
}

/// Expire multiple streams one by one and confirm both views stay consistent
/// after each individual expiry.
#[test]
#[cfg(test)]
fn test_mark_expired_multiple_streams_step_by_step_consistency() {
    let t = setup();
    let c = client(&t);

    t.env.ledger().set_timestamp(0);

    // Create four streams, each ending 100 s apart.
    let ids: soroban_sdk::Vec<u64> = {
        let mut v = soroban_sdk::Vec::new(&t.env);
        for nonce in 0u64..4 {
            let sid = c.create_stream(
                &t.sender, &t.recipient, &t.token_id,
                &((nonce + 1) * 1_000),   // different deposits to get unique IDs
                &((nonce + 1) * 1_000),
                &false,
                &params(nonce),
            );
            v.push_back(sid);
        }
        v
    };

    assert_eq!(assert_active_views_consistent(&c, &t.sender).len(), 4);

    // Expire each stream in order, checking consistency after each step.
    // stream at index 0: end_time = 1_000
    // stream at index 1: end_time = 2_000
    // stream at index 2: end_time = 3_000
    // stream at index 3: end_time = 4_000
    for i in 0..4u32 {
        let expire_at = (i as u64 + 1) * 1_000 + 1; // 1 second past end_time
        t.env.ledger().set_timestamp(expire_at);
        c.mark_expired(&ids.get(i).unwrap());

        let remaining = assert_active_views_consistent(&c, &t.sender);
        let expected_count = 3 - i; // decrements: 3, 2, 1, 0
        assert_eq!(
            remaining.len(), expected_count,
            "after expiring {} stream(s), {} must remain in both views",
            i + 1, expected_count
        );
    }

    // Final state: both views are empty.
    assert_eq!(assert_active_views_consistent(&c, &t.sender).len(), 0);
}

/// A paused stream is already removed from the active index at pause-time.
/// Calling `mark_expired` on a paused-then-expired stream must not corrupt
/// the index (no double-removal panic or phantom entry).
#[test]
#[cfg(test)]
fn test_mark_expired_on_paused_stream_leaves_both_views_empty() {
    let t = setup();
    let c = client(&t);

    t.env.ledger().set_timestamp(0);
    let stream_id = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(0),
    );

    // Pause the stream — this removes it from the active index.
    t.env.ledger().set_timestamp(100);
    c.pause_stream(&stream_id, &t.sender, &None);

    // While paused, the active index must already not contain this stream.
    let ids_paused = assert_active_views_consistent(&c, &t.sender);
    assert_eq!(ids_paused.len(), 0, "paused stream must not appear in active views");

    // Advance well past the original end_time (1_000 s).
    // Note: paused streams have last_pause_time set, so mark_expired checks
    // against the original end_time — the stream is still considered expired
    // once now >= end_time regardless of pause state.
    t.env.ledger().set_timestamp(2_000);
    c.mark_expired(&stream_id);

    // Both views must still be empty and consistent after mark_expired.
    let ids_expired = assert_active_views_consistent(&c, &t.sender);
    assert_eq!(
        ids_expired.len(), 0,
        "both active views must be empty after mark_expired on a paused stream"
    );

    // Stream status must be Expired.
    assert_eq!(
        c.get_stream(&stream_id).status,
        StreamStatus::Expired
    );
}

/// Both views must agree when the sender has streams from other senders also
/// present — the index is per-sender so other senders' streams must not
/// cross-contaminate results.
#[test]
#[cfg(test)]
fn test_mark_expired_per_sender_index_isolation() {
    let t = setup();
    let c = client(&t);

    // A second sender.
    let sender2 = Address::generate(&t.env);
    StellarAssetClient::new(&t.env, &t.token_id).mint(&sender2, &1_000_000);

    t.env.ledger().set_timestamp(0);

    // sender creates one stream.
    let s1 = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(0),
    );

    // sender2 creates one stream.
    let _s2 = c.create_stream(
        &sender2, &t.recipient, &t.token_id,
        &2_000, &2_000, &false,
        &params(0),
    );

    // Expire sender's stream.
    t.env.ledger().set_timestamp(1_001);
    c.mark_expired(&s1);

    // sender's both views empty.
    assert_eq!(assert_active_views_consistent(&c, &t.sender).len(), 0);

    // sender2's both views still contain their one active stream.
    let sender2_ids = assert_active_views_consistent(&c, &sender2);
    assert_eq!(
        sender2_ids.len(), 1,
        "mark_expired on sender's stream must not affect sender2's active index"
    );
}

