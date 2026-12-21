//! Tests for issue #630 — `batch_top_up_streams` must reject a batch that
//! contains a stream whose stored token differs from the `token` parameter.
//!
//! The doc comment states "all streams in the batch must use this token".
//! There was no test verifying that the contract actually validates this per
//! stream_id rather than silently top-up with the wrong token accounting.
//!
//! Acceptance criteria:
//!   • A batch where every stream uses the correct token succeeds.
//!   • A batch that includes one stream funded in a different token is
//!     rejected in full — the correct-token streams are not topped up either.
//!   • The error code for a token mismatch is `TokenNotWhitelisted` (the code
//!     the implementation returns for a token consistency failure).

#![cfg(test)]

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient};
use crate::errors::StreamError;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    vec, Address, Env,
};

struct TestEnv {
    env: Env,
    contract_id: Address,
    token_a: Address,
    token_b: Address,
    sender: Address,
    recipient: Address,
    admin: Address,
}

fn setup() -> TestEnv {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    let contract_id = env.register(SoroStreamContract, ());

    let token_admin = Address::generate(&env);
    let token_a = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();
    let token_b = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);
    let admin = Address::generate(&env);

    // Fund the sender with both tokens.
    StellarAssetClient::new(&env, &token_a).mint(&sender, &100_000_000);
    StellarAssetClient::new(&env, &token_b).mint(&sender, &100_000_000);

    SoroStreamContractClient::new(&env, &contract_id)
        .initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));
    SoroStreamContractClient::new(&env, &contract_id).set_min_duration(&admin, &0u64);

    TestEnv {
        env,
        contract_id,
        token_a,
        token_b,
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

// ─── Tests ──────────────────────────────────────────────────────────────────

/// A homogeneous batch (all streams on the same token) must succeed.
#[test]
fn test_630_homogeneous_batch_succeeds() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let id_a = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_a,
        &10_000i128,
        &1_000u64,
        &false,
        &default_params(0),
    );
    let id_b = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_a,
        &10_000i128,
        &1_000u64,
        &false,
        &default_params(1),
    );

    let pairs = vec![&t.env, (id_a, 1_000i128), (id_b, 1_000i128)];
    c.batch_top_up_streams(&t.sender, &t.token_a, &pairs);

    // Both streams should have an extended end_time.
    let stream_a = c.get_stream(&id_a);
    let stream_b = c.get_stream(&id_b);
    assert!(
        stream_a.end_time > 1_000,
        "stream A end_time must extend after top-up"
    );
    assert!(
        stream_b.end_time > 1_000,
        "stream B end_time must extend after top-up"
    );
}

/// Core: a batch containing one stream with a different token must be rejected.
/// The batch uses `token_a` as the parameter but `stream_b_id` is funded in
/// `token_b`, so the whole batch must fail and neither stream must be mutated.
#[test]
fn test_630_mismatched_token_rejects_entire_batch() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // stream_a uses token_a — matches the batch token parameter.
    let id_a = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_a,
        &10_000i128,
        &1_000u64,
        &false,
        &default_params(0),
    );

    // stream_b uses token_b — deliberately mismatched.
    let id_b = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_b,
        &10_000i128,
        &1_000u64,
        &false,
        &default_params(1),
    );

    let end_a_before = c.get_stream(&id_a).end_time;
    let deposit_a_before = c.get_stream(&id_a).deposit;

    // Pass token_a as the batch token; stream_b uses token_b → mismatch.
    let pairs = vec![&t.env, (id_a, 1_000i128), (id_b, 1_000i128)];
    let result = c.try_batch_top_up_streams(&t.sender, &t.token_a, &pairs);

    assert!(
        result.is_err(),
        "batch with a mismatched stream token must be rejected"
    );
    assert_eq!(
        result.unwrap_err().unwrap(),
        StreamError::TokenNotWhitelisted,
        "mismatch must surface as TokenNotWhitelisted"
    );

    // All-or-none: stream_a must be untouched.
    let stream_a_after = c.get_stream(&id_a);
    assert_eq!(
        stream_a_after.end_time, end_a_before,
        "stream A end_time must be unchanged after rejected batch"
    );
    assert_eq!(
        stream_a_after.deposit, deposit_a_before,
        "stream A deposit must be unchanged after rejected batch"
    );
}

/// A batch where the ONLY stream has the wrong token must also be rejected.
#[test]
fn test_630_single_mismatched_stream_rejected() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let id_b = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_b,
        &10_000i128,
        &1_000u64,
        &false,
        &default_params(0),
    );

    // Provide token_a as batch token but the stream runs on token_b.
    let pairs = vec![&t.env, (id_b, 1_000i128)];
    let result = c.try_batch_top_up_streams(&t.sender, &t.token_a, &pairs);

    assert!(
        result.is_err(),
        "single-stream batch with wrong token must be rejected"
    );
}

/// Verifies that the check is per-stream: the failing stream can be anywhere
/// in the list (not just first or last).
#[test]
fn test_630_mismatched_stream_anywhere_in_batch_rejects() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let id_1 = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_a,
        &10_000i128,
        &1_000u64,
        &false,
        &default_params(0),
    );
    // Middle stream uses wrong token.
    let id_bad = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_b,
        &10_000i128,
        &1_000u64,
        &false,
        &default_params(1),
    );
    let id_3 = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_a,
        &10_000i128,
        &1_000u64,
        &false,
        &default_params(2),
    );

    let pairs = vec![&t.env, (id_1, 1_000i128), (id_bad, 1_000i128), (id_3, 1_000i128)];
    let result = c.try_batch_top_up_streams(&t.sender, &t.token_a, &pairs);

    assert!(
        result.is_err(),
        "batch must be rejected when any stream has the wrong token"
    );
}
