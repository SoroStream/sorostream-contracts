//! Tests for `batch_cancel_streams` (issue: batch_cancel_streams 21+ streams).
//!
//! Covers the specific behaviour called out in the issue:
//!   - Which 20 streams are selected when a sender has 21+ active streams
//!     (insertion / index order — the first 20 in `get_active_ids_by_sender`).
//!   - That the remaining stream(s) beyond the 20-entry cap stay Active.
//!   - That those remaining streams are still claimable after the batch cancel.

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient, StreamError};
use crate::types::{CreateStreamParams, StreamStatus};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::{Client as TokenClient, StellarAssetClient},
    Address, Env,
};

// ── Test environment ─────────────────────────────────────────────────────────

struct TestEnv {
    env: Env,
    contract: Address,
    token: Address,
    sender: Address,
    admin: Address,
}

fn setup() -> TestEnv {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    let contract = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();
    let sender = Address::generate(&env);
    let admin = Address::generate(&env);

    // Mint enough for 25 streams × 100_000 each
    StellarAssetClient::new(&env, &token).mint(&sender, &3_000_000);

    let c = SoroStreamContractClient::new(&env, &contract);
    c.initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));
    c.set_min_duration(&admin, &0u64);

    TestEnv { env, contract, token, sender, admin }
}

fn client(t: &TestEnv) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&t.env, &t.contract)
}

fn balance(t: &TestEnv, who: &Address) -> i128 {
    TokenClient::new(&t.env, &t.token).balance(who)
}

/// Creates a single 1 000-second stream with a fresh recipient and unique nonce.
/// Returns `(stream_id, recipient)`.
fn make_stream(t: &TestEnv, nonce: u64) -> (u64, Address) {
    let recipient = Address::generate(&t.env);
    let c = client(t);
    let stream_id = c.create_stream(
        &t.sender,
        &recipient,
        &t.token,
        &100_000,
        &1000,
        &false,
        &CreateStreamParams {
            nonce,
            cliff_seconds: 0,
            lock_until: 0,
            allow_recipient_termination: false,
            non_transferable: false,
            holdback_amount: 0,
            withdrawal_steps: None,
            min_withdrawal_amount: None,
            requires_recipient_approval: false,
            renew_count: None,
            recurrence: None,
            sponsor: None,
            priority: None,
            tags: None,
            metadata_uri: None,
        },
    );
    (stream_id, recipient)
}

// ── Tests ────────────────────────────────────────────────────────────────────

/// When there are exactly 20 active streams, all 20 are cancelled.
#[test]
fn test_batch_cancel_streams_exactly_20() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let mut ids = std::vec::Vec::new();
    for nonce in 0..20u64 {
        let (id, _) = make_stream(&t, nonce);
        ids.push(id);
    }

    let results = c.batch_cancel_streams(&t.sender);
    assert_eq!(results.len(), 20, "all 20 streams should be processed");

    for &id in &ids {
        assert!(
            c.try_get_stream(&id).is_err(),
            "stream {id} should have been cancelled"
        );
    }
}

/// With 21 active streams the first 20 (by insertion order) are cancelled and
/// the 21st remains Active and claimable.
#[test]
fn test_batch_cancel_streams_21_selects_first_20_by_insertion_order() {
    let t = setup();
    // Extra mint for the 21st stream.
    StellarAssetClient::new(&t.env, &t.token).mint(&t.sender, &100_000);

    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Create 21 streams.  The active-sender index stores them in push-back order.
    let mut ids_and_recipients: std::vec::Vec<(u64, Address)> = std::vec::Vec::new();
    for nonce in 0..21u64 {
        ids_and_recipients.push(make_stream(&t, nonce));
    }

    // Advance time so tokens have accrued.
    t.env.ledger().set_timestamp(500);

    let results = c.batch_cancel_streams(&t.sender);
    assert_eq!(results.len(), 20, "capped at 20 entries");

    // All results should be Ok.
    for i in 0..results.len() {
        assert!(results.get_unchecked(i).is_ok(), "result[{i}] should be Ok");
    }

    // The first 20 streams (nonces 0–19) must be gone.
    for (id, _) in ids_and_recipients.iter().take(20) {
        assert!(
            c.try_get_stream(id).is_err(),
            "stream {id} (first 20) should have been cancelled"
        );
    }

    // The 21st stream (nonce 20) must still be Active.
    let (last_id, last_recipient) = &ids_and_recipients[20];
    let remaining = c.get_stream(last_id);
    assert_eq!(
        remaining.status,
        StreamStatus::Active,
        "stream {last_id} beyond the cap must remain Active"
    );

    // And it must still be claimable.
    let claimable = c.get_claimable(last_id);
    assert!(
        claimable > 0,
        "remaining stream {last_id} should still have a claimable balance"
    );

    // Recipient can withdraw from the remaining stream.
    c.withdraw(last_id, last_recipient);
    let bal = balance(&t, last_recipient);
    assert!(bal > 0, "recipient should receive tokens from the remaining stream");
}

/// With 25 active streams, only the first 20 are cancelled; streams 21–25 remain Active.
#[test]
fn test_batch_cancel_streams_25_leaves_5_active() {
    let t = setup();
    // Mint extra for 5 more streams beyond the 20 already funded.
    StellarAssetClient::new(&t.env, &t.token).mint(&t.sender, &500_000);

    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let mut all_ids: std::vec::Vec<u64> = std::vec::Vec::new();
    for nonce in 0..25u64 {
        let (id, _) = make_stream(&t, nonce);
        all_ids.push(id);
    }

    t.env.ledger().set_timestamp(500);

    let results = c.batch_cancel_streams(&t.sender);
    assert_eq!(results.len(), 20);

    // First 20 cancelled.
    for &id in all_ids.iter().take(20) {
        assert!(c.try_get_stream(&id).is_err(), "stream {id} should be cancelled");
    }

    // Last 5 remain Active.
    for &id in all_ids.iter().skip(20) {
        let stream = c.get_stream(&id);
        assert_eq!(
            stream.status,
            StreamStatus::Active,
            "stream {id} beyond cap must stay Active"
        );
    }
}

/// A second call to `batch_cancel_streams` can cancel the streams that were
/// left over from the first call.
#[test]
fn test_batch_cancel_streams_second_call_clears_remainder() {
    let t = setup();
    StellarAssetClient::new(&t.env, &t.token).mint(&t.sender, &100_000);

    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // 21 streams: first call cancels 20, leaving 1.
    for nonce in 0..21u64 {
        make_stream(&t, nonce);
    }

    c.batch_cancel_streams(&t.sender);

    // One active stream remains.
    let active_after_first = c.get_active_stream_ids_by_sender(&t.sender);
    assert_eq!(active_after_first.len(), 1, "one stream should remain after first batch cancel");

    // Second call cancels it.
    let results2 = c.batch_cancel_streams(&t.sender);
    assert_eq!(results2.len(), 1);
    assert!(results2.get_unchecked(0).is_ok());

    let active_after_second = c.get_active_stream_ids_by_sender(&t.sender);
    assert_eq!(active_after_second.len(), 0, "no active streams should remain after second batch cancel");
}

/// `batch_cancel_streams` with zero active streams returns `BatchLengthMismatch`.
#[test]
fn test_batch_cancel_streams_no_active_streams_errors() {
    let t = setup();
    let c = client(&t);

    let result = c.try_batch_cancel_streams(&t.sender);
    assert_eq!(
        result,
        Err(Ok(StreamError::BatchLengthMismatch)),
        "empty active set must return BatchLengthMismatch"
    );
}

/// Funds accrued by the recipients of the cancelled streams are correctly paid out.
#[test]
fn test_batch_cancel_streams_pays_accrued_to_recipients() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Create 3 streams, each 100_000 deposit over 1000s → flow 100 stroops/s.
    let mut recipients: std::vec::Vec<Address> = std::vec::Vec::new();
    for nonce in 0..3u64 {
        let (_, rec) = make_stream(&t, nonce);
        recipients.push(rec);
    }

    // At t=400: each recipient has earned 400 × 100 = 40_000.
    t.env.ledger().set_timestamp(400);
    c.batch_cancel_streams(&t.sender);

    for rec in &recipients {
        let bal = balance(&t, rec);
        assert_eq!(bal, 40_000, "each recipient should receive their accrued 40_000");
    }
}

/// Sender receives the unstreamed portion back after `batch_cancel_streams`.
#[test]
fn test_batch_cancel_streams_refunds_sender() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // 2 streams × 100_000 each.
    make_stream(&t, 0);
    make_stream(&t, 1);

    let sender_before_cancel = balance(&t, &t.sender);

    // Cancel at t=0: no time elapsed → full refund.
    c.batch_cancel_streams(&t.sender);

    let sender_after_cancel = balance(&t, &t.sender);
    // sender had 0 accrued by recipients at t=0, so full 200_000 refunded.
    assert_eq!(
        sender_after_cancel - sender_before_cancel,
        200_000,
        "sender should get full unstreamed portion back"
    );
}
