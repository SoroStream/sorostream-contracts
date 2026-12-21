//! Tests for `recover_expired` (issue #282) — exact ledger-sequence boundary
//! between "too early to recover" and "recovery now allowed".
//!
//! The grace period is configured in **ledgers** and the contract converts
//! that to seconds using the 5 s/ledger assumption baked into the protocol:
//!
//!   grace_seconds = grace_ledgers × 5
//!   recovery_allowed_at = stream.end_time + grace_seconds
//!
//! These tests pin down the exact timestamp boundary (one second before vs.
//! the first second the recovery is permitted) so regressions are caught.

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient, StreamError};
use crate::types::CreateStreamParams;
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
    recipient: Address,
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
    let recipient = Address::generate(&env);
    let admin = Address::generate(&env);

    StellarAssetClient::new(&env, &token).mint(&sender, &1_000_000);

    let c = SoroStreamContractClient::new(&env, &contract);
    c.initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));
    c.set_min_duration(&admin, &0u64);

    TestEnv { env, contract, token, sender, recipient, admin }
}

fn client(t: &TestEnv) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&t.env, &t.contract)
}

fn make_stream(t: &TestEnv, nonce: u64, duration: u64) -> u64 {
    client(t).create_stream(
        &t.sender,
        &t.recipient,
        &t.token,
        &100_000,
        &duration,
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
    )
}

// ── Tests ────────────────────────────────────────────────────────────────────

/// Calling `recover_expired` before `end_time` fails with `StreamNotComplete`.
#[test]
fn test_recover_expired_before_end_time_fails() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Grace = 10 ledgers → 50 s.  Stream ends at t=1000.
    c.set_grace_period_ledgers(&t.admin, &10u32);
    let stream_id = make_stream(&t, 0, 1000);

    // t=999 — stream has not ended yet.
    t.env.ledger().set_timestamp(999);
    let result = c.try_recover_expired(&stream_id, &t.sender);
    assert_eq!(
        result,
        Err(Ok(StreamError::StreamNotComplete)),
        "must fail before end_time"
    );
}

/// Exactly at `end_time` the stream is past due but still within the grace
/// period, so recovery is not yet allowed.
#[test]
fn test_recover_expired_at_end_time_still_in_grace() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Grace = 10 ledgers → 50 s.  Stream ends at t=1000.
    // Grace window: [1000, 1050).  Recovery allowed at t=1050.
    c.set_grace_period_ledgers(&t.admin, &10u32);
    let stream_id = make_stream(&t, 0, 1000);

    // t=1000 — exactly end_time, still inside grace.
    t.env.ledger().set_timestamp(1000);
    let result = c.try_recover_expired(&stream_id, &t.sender);
    assert_eq!(
        result,
        Err(Ok(StreamError::StreamNotActive)),
        "must fail at end_time (still within grace)"
    );
}

/// One second before the grace period expires recovery is still blocked.
#[test]
fn test_recover_expired_one_second_before_grace_end_fails() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Grace = 10 ledgers → 50 s.  Stream ends at t=1000.
    // Grace window ends at t=1050.  One second before: t=1049.
    c.set_grace_period_ledgers(&t.admin, &10u32);
    let stream_id = make_stream(&t, 0, 1000);

    t.env.ledger().set_timestamp(1049);
    let result = c.try_recover_expired(&stream_id, &t.sender);
    assert_eq!(
        result,
        Err(Ok(StreamError::StreamNotActive)),
        "must fail one second before grace window closes"
    );
}

/// At exactly `end_time + grace_seconds` recovery is first allowed.
#[test]
fn test_recover_expired_exactly_at_grace_end_succeeds() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Grace = 10 ledgers → 50 s.  Stream ends at t=1000.
    // First allowed moment: t=1050.
    c.set_grace_period_ledgers(&t.admin, &10u32);
    let stream_id = make_stream(&t, 0, 1000);

    t.env.ledger().set_timestamp(1050);
    let result = c.try_recover_expired(&stream_id, &t.sender);
    assert!(
        result.is_ok(),
        "recover_expired must succeed exactly at end_time + grace_seconds"
    );
    // Stream should be removed.
    assert!(c.try_get_stream(&stream_id).is_err(), "stream should be removed after recovery");
}

/// Recovery long after the grace period also succeeds.
#[test]
fn test_recover_expired_well_after_grace_succeeds() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    c.set_grace_period_ledgers(&t.admin, &10u32);
    let stream_id = make_stream(&t, 0, 1000);

    // t=5000 — well past grace.
    t.env.ledger().set_timestamp(5000);
    let result = c.try_recover_expired(&stream_id, &t.sender);
    assert!(result.is_ok(), "recovery must succeed well after grace period");
}

/// When grace = 0 recovery is allowed immediately after `end_time`.
#[test]
fn test_recover_expired_zero_grace_allows_immediate_recovery() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Grace = 0 → no grace period.
    c.set_grace_period_ledgers(&t.admin, &0u32);
    let stream_id = make_stream(&t, 0, 1000);

    // t=1000 — just past end_time, grace = 0.
    t.env.ledger().set_timestamp(1000);
    let result = c.try_recover_expired(&stream_id, &t.sender);
    assert!(
        result.is_ok(),
        "with grace=0, recovery should be allowed immediately at end_time"
    );
}

/// The recovered funds (remaining deposit minus withdrawn) are transferred back
/// to the sender.
#[test]
fn test_recover_expired_refunds_remaining_deposit() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    c.set_grace_period_ledgers(&t.admin, &0u32);
    let stream_id = make_stream(&t, 0, 1000);

    let sender_before = TokenClient::new(&t.env, &t.token).balance(&t.sender);

    // No withdrawals — full deposit should be returned.
    t.env.ledger().set_timestamp(1001);
    c.recover_expired(&stream_id, &t.sender);

    let sender_after = TokenClient::new(&t.env, &t.token).balance(&t.sender);
    assert_eq!(
        sender_after - sender_before,
        100_000,
        "sender should recover the full unstreamed deposit"
    );
}

/// If the recipient withdrew some tokens before expiry, only the remaining
/// balance is returned to the sender on recovery.
#[test]
fn test_recover_expired_refunds_only_remaining_after_partial_withdrawal() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    c.set_grace_period_ledgers(&t.admin, &0u32);
    let stream_id = make_stream(&t, 0, 1000);

    // Recipient withdraws at t=300: earns 300 × 100 = 30_000.
    t.env.ledger().set_timestamp(300);
    c.withdraw(&stream_id, &t.recipient);

    let sender_before_recovery = TokenClient::new(&t.env, &t.token).balance(&t.sender);

    // Recover after end_time.
    t.env.ledger().set_timestamp(1001);
    c.recover_expired(&stream_id, &t.sender);

    let sender_after_recovery = TokenClient::new(&t.env, &t.token).balance(&t.sender);
    // Remaining = 100_000 - 30_000 = 70_000.
    assert_eq!(
        sender_after_recovery - sender_before_recovery,
        70_000,
        "only the unstreamed remainder should be returned to sender"
    );
}

/// Only the stream's sender can call `recover_expired`; a non-sender receives `NotSender`.
#[test]
fn test_recover_expired_non_sender_fails() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    c.set_grace_period_ledgers(&t.admin, &0u32);
    let stream_id = make_stream(&t, 0, 1000);

    t.env.ledger().set_timestamp(1001);
    let impostor = Address::generate(&t.env);
    let result = c.try_recover_expired(&stream_id, &impostor);
    assert_eq!(
        result,
        Err(Ok(StreamError::NotSender)),
        "non-sender must not be able to recover"
    );
}

/// Verifies the boundary with a larger grace period (100 ledgers = 500 s).
#[test]
fn test_recover_expired_boundary_larger_grace_period() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Grace = 100 ledgers → 500 s.  Stream duration = 2000 s → ends at t=2000.
    // Grace window ends at t=2500.
    c.set_grace_period_ledgers(&t.admin, &100u32);
    let stream_id = make_stream(&t, 0, 2000);

    // t=2499 — one second before grace closes → still blocked.
    t.env.ledger().set_timestamp(2499);
    let result_before = c.try_recover_expired(&stream_id, &t.sender);
    assert_eq!(
        result_before,
        Err(Ok(StreamError::StreamNotActive)),
        "must fail one second before large grace window closes"
    );

    // t=2500 — exactly at grace end → first allowed moment.
    t.env.ledger().set_timestamp(2500);
    let result_at = c.try_recover_expired(&stream_id, &t.sender);
    assert!(
        result_at.is_ok(),
        "must succeed exactly at end_time + grace_seconds for larger grace period"
    );
}
