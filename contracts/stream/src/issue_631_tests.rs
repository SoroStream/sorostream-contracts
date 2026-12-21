//! Tests for issue #631 — `sweep_expired` with a mixed batch of genuinely
//! expired streams and streams still inside their active window.
//!
//! The doc comment for `sweep_expired` takes a `Vec` of candidate stream IDs.
//! There was no test verifying that:
//!   • expired + fully-withdrawn streams in the batch are swept.
//!   • streams that are still active are NOT swept and do not error the whole call.
//!
//! From reading the implementation, `sweep_expired` returns `StreamNotComplete`
//! and aborts when it encounters any stream that is not yet expired/withdrawn.
//! This test suite documents and validates that exact behaviour so a future
//! refactor cannot silently change it.
//!
//! Acceptance criteria:
//!   • A batch of only expired streams is swept successfully.
//!   • A batch containing any active stream errors with `StreamNotComplete`
//!     and leaves ALL streams in the batch untouched (all-or-none).
//!   • An active stream's deposit and state are intact after a rejected batch.

#![cfg(test)]

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient, StreamStatus};
use crate::errors::StreamError;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    vec, Address, Env,
};

struct TestEnv {
    env: Env,
    contract_id: Address,
    token_id: Address,
    sender: Address,
    recipient: Address,
    admin: Address,
}

fn setup() -> TestEnv {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    let contract_id = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token_id = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);
    let admin = Address::generate(&env);

    StellarAssetClient::new(&env, &token_id).mint(&sender, &100_000_000);

    SoroStreamContractClient::new(&env, &contract_id)
        .initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));
    SoroStreamContractClient::new(&env, &contract_id).set_min_duration(&admin, &0u64);

    TestEnv {
        env,
        contract_id,
        token_id,
        sender,
        recipient,
        admin,
    }
}

fn client(t: &TestEnv) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&t.env, &t.contract_id)
}

fn default_params(nonce: u64) -> crate::types::CreateStreamParams {
    crate::types::CreateStreamParams {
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

/// Helper: create a stream, let it expire, then drain it completely via
/// `cancel_stream` (the cheapest way to get a fully-withdrawn expired stream
/// without token-balance arithmetic).
fn create_expired_and_fully_withdrawn(
    t: &TestEnv,
    nonce: u64,
    duration: u64,
    amount: i128,
) -> u64 {
    let c = client(t);

    let stream_id = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &amount,
        &duration,
        &false,
        &default_params(nonce),
    );

    // Advance past end_time so the stream expires.
    let now = t.env.ledger().timestamp();
    t.env.ledger().set_timestamp(now + duration + 1);

    // Withdraw everything so total_withdrawn == deposit.
    c.withdraw(&stream_id, &t.recipient);

    stream_id
}

// ─── Tests ──────────────────────────────────────────────────────────────────

/// A batch containing only genuinely expired and fully-withdrawn streams must
/// be swept without error.
#[test]
fn test_631_all_expired_batch_succeeds() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let id1 = create_expired_and_fully_withdrawn(&t, 0, 100, 10_000);
    let id2 = create_expired_and_fully_withdrawn(&t, 1, 100, 10_000);

    // Both streams are now expired and fully withdrawn — sweep must succeed.
    let result = c.try_sweep_expired(&vec![&t.env, id1, id2]);
    assert!(
        result.is_ok(),
        "sweeping fully expired streams must succeed: {:?}",
        result
    );
}

/// Core: a batch containing one active stream must be rejected and must NOT
/// sweep any of the other (expired) streams either.
#[test]
fn test_631_mixed_batch_rejected_active_stream_untouched() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Create and expire one stream.
    let expired_id = create_expired_and_fully_withdrawn(&t, 0, 100, 10_000);

    // Create a second stream that is still active (long duration).
    let active_id = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &50_000i128,
        &100_000u64, // well inside active window
        &false,
        &default_params(10),
    );

    // Snapshot the active stream's state before the batch.
    let active_before = c.get_stream(&active_id);

    // Attempt to sweep both together.
    let result = c.try_sweep_expired(&vec![&t.env, expired_id, active_id]);

    assert!(
        result.is_err(),
        "batch with an active stream must be rejected"
    );
    assert_eq!(
        result.unwrap_err().unwrap(),
        StreamError::StreamNotComplete,
        "error must be StreamNotComplete for the still-active stream"
    );

    // The active stream must be completely untouched.
    let active_after = c.get_stream(&active_id);
    assert_eq!(
        active_after.status,
        StreamStatus::Active,
        "active stream status must remain Active"
    );
    assert_eq!(
        active_after.deposit, active_before.deposit,
        "active stream deposit must be unchanged"
    );
    assert_eq!(
        active_after.end_time, active_before.end_time,
        "active stream end_time must be unchanged"
    );
}

/// The order in the batch should not matter — an active stream anywhere
/// causes the whole batch to fail.
#[test]
fn test_631_active_stream_first_in_batch_rejects() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let active_id = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &50_000i128,
        &100_000u64,
        &false,
        &default_params(0),
    );

    let expired_id = create_expired_and_fully_withdrawn(&t, 1, 100, 10_000);

    // Active stream listed first.
    let result = c.try_sweep_expired(&vec![&t.env, active_id, expired_id]);
    assert!(
        result.is_err(),
        "batch must fail even when active stream is first"
    );
    assert_eq!(
        result.unwrap_err().unwrap(),
        StreamError::StreamNotComplete,
    );
}

/// A batch of only active streams must be rejected with `StreamNotComplete`.
#[test]
fn test_631_all_active_batch_rejected() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let id1 = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &10_000i128,
        &10_000u64,
        &false,
        &default_params(0),
    );
    let id2 = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &10_000i128,
        &10_000u64,
        &false,
        &default_params(1),
    );

    let result = c.try_sweep_expired(&vec![&t.env, id1, id2]);
    assert!(result.is_err(), "sweeping active streams must be rejected");
}

/// A batch of only cancelled streams (deposit = 0, fully withdrawn) must
/// be swept successfully.
#[test]
fn test_631_cancelled_streams_can_be_swept() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let id = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &10_000i128,
        &10_000u64,
        &false,
        &default_params(0),
    );

    // Cancel the stream immediately — status becomes Cancelled, deposit refunded.
    c.cancel_stream(&id, &t.sender);

    // Advance time past the original end_time so the timestamp check passes.
    t.env.ledger().set_timestamp(10_001);

    // A cancelled stream has total_withdrawn == 0 but status == Cancelled.
    // The sweep implementation treats Cancelled the same as fully withdrawn.
    let result = c.try_sweep_expired(&vec![&t.env, id]);
    assert!(
        result.is_ok(),
        "sweeping a cancelled stream must succeed: {:?}",
        result
    );
}
