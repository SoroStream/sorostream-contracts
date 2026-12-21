// new_sender_cap_tests.rs
//
// Issue: set_new_sender_stream_cap / get_new_sender_stream_cap is checked in
// create_stream's validation path.  These tests confirm the same cap is
// enforced consistently when a new, un-promoted sender calls
// create_stream_scheduled or create_stream_with_curve.
//
// Tests:
//  1. Cap is enforced on create_stream_scheduled for un-promoted sender.
//  2. Cap is enforced on create_stream_with_curve for un-promoted sender.
//  3. Promoted sender bypasses the cap on create_stream_scheduled.
//  4. Promoted sender bypasses the cap on create_stream_with_curve.
//  5. Cap = 0 (unlimited) allows creation on both paths.
//  6. Cap enforced uniformly: slots filled via one path block the other.
#![cfg(test)]

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient};
use crate::errors::StreamError;
use crate::types::{CreateStreamParams, VestingCurve};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env,
};

// ── Setup ─────────────────────────────────────────────────────────────────────

struct T {
    env:         Env,
    contract_id: Address,
    token_id:    Address,
    admin:       Address,
    sender:      Address,
}

fn setup() -> T {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    let contract_id = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token_id = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();
    let sender = Address::generate(&env);
    let admin  = Address::generate(&env);

    StellarAssetClient::new(&env, &token_id).mint(&sender, &1_000_000_000_000);

    let c = SoroStreamContractClient::new(&env, &contract_id);
    c.initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));
    c.add_token_to_whitelist(&admin, &token_id);
    c.set_min_duration(&admin, &0u64);

    env.ledger().set_timestamp(1_000);

    T { env, contract_id, token_id, admin, sender }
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

// ── Test 1 ─────────────────────────────────────────────────────────────────────
/// An un-promoted sender cannot exceed the new-sender cap via create_stream_scheduled.
#[test]
fn test_scheduled_blocked_at_new_sender_cap() {
    let t = setup();
    let c = client(&t);

    const CAP: u32 = 2;
    c.set_new_sender_stream_cap(&CAP);

    // Fill to cap using scheduled creation.
    for n in 0..CAP {
        let recipient = Address::generate(&t.env);
        let start_time = 2_000u64 + n as u64 * 1_000;
        c.create_stream_scheduled(
            &t.sender, &recipient, &t.token_id,
            &10_000i128, &1_000u64,
            &start_time, &0u64, &(n as u64),
            &false, &None::<u32>,
        );
    }

    // The (cap + 1)-th stream must be rejected.
    let recipient = Address::generate(&t.env);
    let result = c.try_create_stream_scheduled(
        &t.sender, &recipient, &t.token_id,
        &10_000i128, &1_000u64,
        &5_000u64, &0u64, &(CAP as u64),
        &false, &None::<u32>,
    );

    assert!(result.is_err(), "cap+1 scheduled stream must be rejected");
    assert_eq!(
        result.unwrap_err().unwrap(),
        StreamError::NewSenderStreamCapExceeded,
        "expected NewSenderStreamCapExceeded"
    );
}

// ── Test 2 ─────────────────────────────────────────────────────────────────────
/// An un-promoted sender cannot exceed the new-sender cap via create_stream_with_curve.
#[test]
fn test_curve_blocked_at_new_sender_cap() {
    let t = setup();
    let c = client(&t);

    const CAP: u32 = 2;
    c.set_new_sender_stream_cap(&CAP);

    // Fill to cap using curve creation.
    for n in 0..CAP {
        let recipient = Address::generate(&t.env);
        c.create_stream_with_curve(
            &t.sender, &recipient, &t.token_id,
            &10_000i128, &1_000u64,
            &0u64, &(n as u64),
            &false, &0u64, &false,
            &VestingCurve::Linear,
        );
    }

    // The (cap + 1)-th stream must be rejected.
    let recipient = Address::generate(&t.env);
    let result = c.try_create_stream_with_curve(
        &t.sender, &recipient, &t.token_id,
        &10_000i128, &1_000u64,
        &0u64, &(CAP as u64),
        &false, &0u64, &false,
        &VestingCurve::Linear,
    );

    assert!(result.is_err(), "cap+1 curve stream must be rejected");
    assert_eq!(
        result.unwrap_err().unwrap(),
        StreamError::NewSenderStreamCapExceeded,
        "expected NewSenderStreamCapExceeded"
    );
}

// ── Test 3 ─────────────────────────────────────────────────────────────────────
/// A promoted sender bypasses the cap on create_stream_scheduled.
#[test]
fn test_promoted_sender_bypasses_cap_on_scheduled() {
    let t = setup();
    let c = client(&t);

    // Tight cap; threshold = 1 so the first creation promotes the sender.
    c.set_new_sender_stream_cap(&1u32);
    c.set_sender_promotion_threshold(&1u32);

    // First creation hits the threshold → sender is now promoted.
    let r0 = Address::generate(&t.env);
    c.create_stream_scheduled(
        &t.sender, &r0, &t.token_id,
        &10_000i128, &1_000u64,
        &2_000u64, &0u64, &0u64,
        &false, &None::<u32>,
    );
    assert!(c.is_sender_promoted(&t.sender), "sender should be promoted now");

    // Despite cap = 1, promoted sender can create more streams.
    let r1 = Address::generate(&t.env);
    c.create_stream_scheduled(
        &t.sender, &r1, &t.token_id,
        &10_000i128, &1_000u64,
        &4_000u64, &0u64, &1u64,
        &false, &None::<u32>,
    );

    let r2 = Address::generate(&t.env);
    c.create_stream_scheduled(
        &t.sender, &r2, &t.token_id,
        &10_000i128, &1_000u64,
        &6_000u64, &0u64, &2u64,
        &false, &None::<u32>,
    );
}

// ── Test 4 ─────────────────────────────────────────────────────────────────────
/// A promoted sender bypasses the cap on create_stream_with_curve.
#[test]
fn test_promoted_sender_bypasses_cap_on_curve() {
    let t = setup();
    let c = client(&t);

    c.set_new_sender_stream_cap(&1u32);
    c.set_sender_promotion_threshold(&1u32);

    let r0 = Address::generate(&t.env);
    c.create_stream_with_curve(
        &t.sender, &r0, &t.token_id,
        &10_000i128, &1_000u64,
        &0u64, &0u64,
        &false, &0u64, &false,
        &VestingCurve::Linear,
    );
    assert!(c.is_sender_promoted(&t.sender));

    // Further creations must succeed for a promoted sender.
    let r1 = Address::generate(&t.env);
    c.create_stream_with_curve(
        &t.sender, &r1, &t.token_id,
        &10_000i128, &1_000u64,
        &0u64, &1u64,
        &false, &0u64, &false,
        &VestingCurve::Linear,
    );

    let r2 = Address::generate(&t.env);
    c.create_stream_with_curve(
        &t.sender, &r2, &t.token_id,
        &10_000i128, &1_000u64,
        &0u64, &2u64,
        &false, &0u64, &false,
        &VestingCurve::Linear,
    );
}

// ── Test 5 ─────────────────────────────────────────────────────────────────────
/// Cap = 0 means unlimited — both paths accept any number of streams.
#[test]
fn test_cap_zero_means_unlimited_on_both_paths() {
    let t = setup();
    let c = client(&t);

    // Start with a tight cap, then lift to 0.
    c.set_new_sender_stream_cap(&1u32);
    c.set_new_sender_stream_cap(&0u32);

    for n in 0..5u64 {
        let r = Address::generate(&t.env);
        c.create_stream_scheduled(
            &t.sender, &r, &t.token_id,
            &10_000i128, &1_000u64,
            &(2_000u64 + n * 2_000), &0u64, &n,
            &false, &None::<u32>,
        );
    }
    for n in 10..15u64 {
        let r = Address::generate(&t.env);
        c.create_stream_with_curve(
            &t.sender, &r, &t.token_id,
            &10_000i128, &1_000u64,
            &0u64, &n,
            &false, &0u64, &false,
            &VestingCurve::Linear,
        );
    }
}

// ── Test 6 ─────────────────────────────────────────────────────────────────────
/// The cap is shared across all creation paths: filling it via one path
/// blocks the other.
#[test]
fn test_cap_shared_across_creation_paths() {
    let t = setup();
    let c = client(&t);

    const CAP: u32 = 2;
    c.set_new_sender_stream_cap(&CAP);

    // Fill one slot via curve, one via scheduled.
    let r0 = Address::generate(&t.env);
    c.create_stream_with_curve(
        &t.sender, &r0, &t.token_id,
        &10_000i128, &1_000u64,
        &0u64, &0u64,
        &false, &0u64, &false,
        &VestingCurve::Linear,
    );
    let r1 = Address::generate(&t.env);
    c.create_stream_scheduled(
        &t.sender, &r1, &t.token_id,
        &10_000i128, &1_000u64,
        &2_000u64, &0u64, &1u64,
        &false, &None::<u32>,
    );

    // Both should now be blocked — 2 slots taken, cap = 2.
    let r2 = Address::generate(&t.env);
    let err_sched = c.try_create_stream_scheduled(
        &t.sender, &r2, &t.token_id,
        &10_000i128, &1_000u64,
        &4_000u64, &0u64, &2u64,
        &false, &None::<u32>,
    );
    assert!(err_sched.is_err());
    assert_eq!(
        err_sched.unwrap_err().unwrap(),
        StreamError::NewSenderStreamCapExceeded
    );

    let r3 = Address::generate(&t.env);
    let err_curve = c.try_create_stream_with_curve(
        &t.sender, &r3, &t.token_id,
        &10_000i128, &1_000u64,
        &0u64, &3u64,
        &false, &0u64, &false,
        &VestingCurve::Linear,
    );
    assert!(err_curve.is_err());
    assert_eq!(
        err_curve.unwrap_err().unwrap(),
        StreamError::NewSenderStreamCapExceeded
    );
}
