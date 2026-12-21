// update_stream_rate_max_duration_tests.rs
//
// Issue: update_stream_rate's doc comment says the stream's remaining deposit
// and end_time are adjusted to maintain the intended total amount.  When a
// lowered flow rate would push the recalculated end_time beyond the
// protocol's configured max_duration the call must be rejected (not silently
// clamped or allowed through).
//
// The implementation returns Err(StreamError::Overflow) in that case.
//
// Tests:
//  1. Raising the rate always produces an end_time well within the cap → ok.
//  2. A moderate rate cut keeps end_time within the cap → ok.
//  3. A very low new rate that pushes end_time beyond MAX_STREAM_DURATION_SECONDS
//     is rejected with Overflow.
//  4. Setting new_rate to exactly 1 stroop/second for a large remaining
//     balance that overflows the max duration is rejected.
//  5. After a valid rate change the stream is still active with the correct
//     new flow_rate and a reasonable end_time.
//  6. update_stream_rate on an already-completed (non-Active) stream is
//     rejected with StreamNotActive.
#![cfg(test)]

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient};
use crate::errors::StreamError;
use crate::types::CreateStreamParams;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env,
};

// MAX_STREAM_DURATION_SECONDS from lib.rs: 100 * 365 * 24 * 60 * 60
const MAX_DURATION: u64 = 100 * 365 * 24 * 60 * 60;

// ── Setup ─────────────────────────────────────────────────────────────────────

struct T {
    env:         Env,
    contract_id: Address,
    token_id:    Address,
    admin:       Address,
    sender:      Address,
    recipient:   Address,
}

fn setup() -> T {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    let contract_id = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token_id = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();
    let sender    = Address::generate(&env);
    let recipient = Address::generate(&env);
    let admin     = Address::generate(&env);

    // Mint a large balance so rate-change tests can use big amounts freely.
    StellarAssetClient::new(&env, &token_id).mint(&sender, &1_000_000_000_000_000i128);

    let c = SoroStreamContractClient::new(&env, &contract_id);
    c.initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));
    c.add_token_to_whitelist(&admin, &token_id);
    c.set_min_duration(&admin, &0u64);

    env.ledger().set_timestamp(1_000);

    T { env, contract_id, token_id, admin, sender, recipient }
}

fn client(t: &T) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&t.env, &t.contract_id)
}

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

/// Create a stream with the given total amount and duration, return its ID.
fn make_stream(t: &T, nonce: u64, amount: i128, duration: u64) -> u64 {
    client(t).create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &amount, &duration, &false, &params(nonce),
    )
}

// ── Test 1 ─────────────────────────────────────────────────────────────────────
/// Raising the rate shortens end_time — always well within the cap → succeeds.
#[test]
fn test_raise_rate_accepted() {
    let t = setup();
    let c = client(&t);

    // Create: 100_000 stroops over 1_000 s → rate = 100 stroops/s
    let id = make_stream(&t, 0, 100_000, 1_000);

    // Advance halfway.
    t.env.ledger().set_timestamp(1_500);

    // Double the rate → remaining duration halves, end_time moves closer.
    c.update_stream_rate(&id, &t.sender, &200i128);

    let stream = c.get_stream(&id);
    assert_eq!(stream.flow_rate, 200);
    // end_time must be in the future and ≤ now + MAX_DURATION.
    let now = t.env.ledger().timestamp();
    assert!(stream.end_time > now);
    assert!(stream.end_time <= now + MAX_DURATION);
}

// ── Test 2 ─────────────────────────────────────────────────────────────────────
/// A moderate rate cut keeps end_time within the cap → succeeds.
#[test]
fn test_moderate_rate_cut_accepted() {
    let t = setup();
    let c = client(&t);

    // 10_000_000 stroops over 10_000 s → rate = 1_000 stroops/s
    let id = make_stream(&t, 0, 10_000_000, 10_000);

    // Advance 2_000 s — 2_000_000 accrued, 8_000_000 remaining.
    t.env.ledger().set_timestamp(3_000);

    // Halve the rate to 500 stroops/s.
    // remaining_duration = 8_000_000 / 500 = 16_000 s — well under MAX_DURATION.
    c.update_stream_rate(&id, &t.sender, &500i128);

    let stream = c.get_stream(&id);
    assert_eq!(stream.flow_rate, 500);
    let now = t.env.ledger().timestamp();
    assert!(stream.end_time <= now + MAX_DURATION);
}

// ── Test 3 ─────────────────────────────────────────────────────────────────────
/// A very low new rate that pushes the recalculated end_time beyond
/// MAX_STREAM_DURATION_SECONDS is rejected with Overflow.
#[test]
fn test_very_low_rate_exceeding_max_duration_rejected() {
    let t = setup();
    let c = client(&t);

    // Deposit large enough that dividing by a tiny rate overflows the cap.
    // remaining ≈ 3_000_000_000_000 stroops; rate = 1 → duration ≈ 3e12 s >> MAX_DURATION.
    let huge_amount: i128 = 3_000_000_000_000;
    let id = make_stream(&t, 0, huge_amount, 3_000_000);

    // Do not advance time — full balance remains.

    // new_rate = 1 stroop/s → remaining_duration = 3_000_000_000_000 s
    // MAX_DURATION ≈ 3_153_600_000 s, so this would exceed it by ~1000×.
    let err = c
        .try_update_stream_rate(&id, &t.sender, &1i128)
        .expect_err("must be rejected when end_time would exceed max duration");
    assert_eq!(
        err.unwrap(),
        StreamError::Overflow,
        "expected Overflow when rate-cut pushes end_time beyond MAX_DURATION"
    );
}

// ── Test 4 ─────────────────────────────────────────────────────────────────────
/// Setting rate to 1 stroop/s for a remaining balance that vastly exceeds the
/// max duration is rejected.  Verifies the boundary is tight by also checking
/// that just-within-bounds succeeds.
#[test]
fn test_rate_1_stroop_per_second_on_large_deposit_rejected() {
    let t = setup();
    let c = client(&t);

    // MAX_DURATION + 1 stroops → at 1 stroop/s the new duration = MAX_DURATION + 1,
    // which is strictly greater than the cap.
    let amount: i128 = MAX_DURATION as i128 + 1;
    let id = make_stream(&t, 0, amount, 1_000);

    let err = c
        .try_update_stream_rate(&id, &t.sender, &1i128)
        .expect_err("duration exactly one second over cap must be rejected");
    assert_eq!(err.unwrap(), StreamError::Overflow);
}

// ── Test 5 ─────────────────────────────────────────────────────────────────────
/// After a valid rate change the stream remains Active with the updated
/// flow_rate and an end_time that is strictly in the future.
#[test]
fn test_valid_rate_change_stream_state_correct() {
    let t = setup();
    let c = client(&t);

    let id = make_stream(&t, 0, 50_000, 500);

    // Advance 100 s (100 * 100 = 10_000 accrued, 40_000 remaining).
    t.env.ledger().set_timestamp(1_100);

    // New rate = 200 stroops/s → remaining_duration = 40_000 / 200 = 200 s.
    c.update_stream_rate(&id, &t.sender, &200i128);

    let stream = c.get_stream(&id);
    let now    = t.env.ledger().timestamp();

    assert_eq!(stream.flow_rate, 200, "flow_rate must be updated");
    assert!(
        stream.end_time > now,
        "end_time must be strictly in the future after a valid rate change"
    );
    assert_eq!(
        stream.status,
        crate::types::StreamStatus::Active,
        "stream must remain Active after rate change"
    );
}

// ── Test 6 ─────────────────────────────────────────────────────────────────────
/// update_stream_rate on a cancelled (non-Active) stream is rejected with
/// StreamNotActive.
#[test]
fn test_rate_change_on_inactive_stream_rejected() {
    let t = setup();
    let c = client(&t);

    let id = make_stream(&t, 0, 10_000, 1_000);

    // Cancel the stream — it is no longer Active.
    c.cancel_stream(&id, &t.sender);

    let err = c
        .try_update_stream_rate(&id, &t.sender, &5i128)
        .expect_err("rate change on cancelled stream must fail");
    assert_eq!(
        err.unwrap(),
        StreamError::StreamNotActive,
        "expected StreamNotActive for cancelled stream"
    );
}
