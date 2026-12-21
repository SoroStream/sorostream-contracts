// holdback_double_settle_tests.rs
//
// Issue: claw_back_holdback and release_holdback both settle a stream's
// holdback_amount exactly once.  These tests confirm that after one of the
// two operations succeeds, the other (or a second call to the same function)
// fails with a clear error rather than attempting a second token transfer.
//
// Tests:
//  1. release_holdback succeeds once; a second release_holdback fails.
//  2. claw_back_holdback succeeds once; a second claw_back_holdback fails.
//  3. release_holdback succeeds; subsequent claw_back_holdback fails.
//  4. claw_back_holdback succeeds; subsequent release_holdback fails.
//  5. No holdback configured → both operations fail with ZeroAmount.
//  6. Tokens flow to the correct parties (recipient vs sender).
#![cfg(test)]

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient};
use crate::errors::StreamError;
use crate::types::CreateStreamParams;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::{Client as TokenClient, StellarAssetClient},
    Address, Env,
};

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

    StellarAssetClient::new(&env, &token_id).mint(&sender, &1_000_000_000_000);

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

/// Create a stream with the given holdback amount and return its ID.
fn create_with_holdback(t: &T, nonce: u64, holdback: i128) -> u64 {
    let c = client(t);
    // total amount = streaming portion + holdback
    let total = 20_000i128;
    let p = CreateStreamParams {
        cliff_seconds: 0,
        nonce,
        renew_count: None,
        recurrence: None,
        lock_until: 0,
        allow_recipient_termination: false,
        non_transferable: false,
        holdback_amount: holdback,
        withdrawal_steps: None,
        min_withdrawal_amount: None,
        sponsor: None,
        requires_recipient_approval: false,
        priority: None,
        tags: None,
        metadata_uri: None,
    };
    c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &total, &1_000u64, &false, &p,
    )
}

// ── Test 1 ─────────────────────────────────────────────────────────────────────
/// release_holdback succeeds the first time; a second call to release_holdback
/// on the same stream fails with StreamNotActive (already settled).
#[test]
fn test_double_release_holdback_rejected() {
    let t  = setup();
    let c  = client(&t);
    let id = create_with_holdback(&t, 0, 5_000);

    // First release must succeed.
    c.release_holdback(&id, &t.sender);

    // Second release must be rejected.
    let err = c
        .try_release_holdback(&id, &t.sender)
        .expect_err("second release must fail");
    assert_eq!(
        err.unwrap(),
        StreamError::StreamNotActive,
        "expected StreamNotActive after holdback already settled"
    );
}

// ── Test 2 ─────────────────────────────────────────────────────────────────────
/// claw_back_holdback succeeds the first time; a second call fails with
/// StreamNotActive (already settled).
#[test]
fn test_double_clawback_holdback_rejected() {
    let t  = setup();
    let c  = client(&t);
    let id = create_with_holdback(&t, 0, 5_000);

    c.claw_back_holdback(&id, &t.sender);

    let err = c
        .try_claw_back_holdback(&id, &t.sender)
        .expect_err("second clawback must fail");
    assert_eq!(
        err.unwrap(),
        StreamError::StreamNotActive,
        "expected StreamNotActive after holdback already settled"
    );
}

// ── Test 3 ─────────────────────────────────────────────────────────────────────
/// After release_holdback succeeds, claw_back_holdback must fail.
#[test]
fn test_clawback_after_release_rejected() {
    let t  = setup();
    let c  = client(&t);
    let id = create_with_holdback(&t, 0, 5_000);

    c.release_holdback(&id, &t.sender);

    let err = c
        .try_claw_back_holdback(&id, &t.sender)
        .expect_err("clawback after release must fail");
    assert_eq!(
        err.unwrap(),
        StreamError::StreamNotActive,
        "expected StreamNotActive"
    );
}

// ── Test 4 ─────────────────────────────────────────────────────────────────────
/// After claw_back_holdback succeeds, release_holdback must fail.
#[test]
fn test_release_after_clawback_rejected() {
    let t  = setup();
    let c  = client(&t);
    let id = create_with_holdback(&t, 0, 5_000);

    c.claw_back_holdback(&id, &t.sender);

    let err = c
        .try_release_holdback(&id, &t.sender)
        .expect_err("release after clawback must fail");
    assert_eq!(
        err.unwrap(),
        StreamError::StreamNotActive,
        "expected StreamNotActive"
    );
}

// ── Test 5 ─────────────────────────────────────────────────────────────────────
/// When no holdback is configured (holdback_amount = 0), both
/// release_holdback and claw_back_holdback must fail with ZeroAmount.
#[test]
fn test_no_holdback_returns_zero_amount() {
    let t  = setup();
    let c  = client(&t);
    let id = create_with_holdback(&t, 0, 0); // no holdback

    let err_release = c
        .try_release_holdback(&id, &t.sender)
        .expect_err("release must fail when no holdback");
    assert_eq!(err_release.unwrap(), StreamError::ZeroAmount);

    let err_clawback = c
        .try_claw_back_holdback(&id, &t.sender)
        .expect_err("clawback must fail when no holdback");
    assert_eq!(err_clawback.unwrap(), StreamError::ZeroAmount);
}

// ── Test 6 ─────────────────────────────────────────────────────────────────────
/// release_holdback sends the escrow to the recipient; claw_back_holdback
/// sends it to the sender.  Verify token balances move to the right party.
#[test]
fn test_holdback_transfer_direction() {
    // --- release goes to recipient ---
    {
        let t  = setup();
        let c  = client(&t);
        let token = TokenClient::new(&t.env, &t.token_id);

        let holdback = 5_000i128;
        let id       = create_with_holdback(&t, 0, holdback);

        let recipient_before = token.balance(&t.recipient);
        let sender_before    = token.balance(&t.sender);

        c.release_holdback(&id, &t.sender);

        assert_eq!(
            token.balance(&t.recipient) - recipient_before,
            holdback,
            "recipient should receive exactly the holdback amount"
        );
        assert_eq!(
            token.balance(&t.sender),
            sender_before,
            "sender balance must not change on release"
        );
    }

    // --- clawback goes to sender ---
    {
        let t  = setup();
        let c  = client(&t);
        let token = TokenClient::new(&t.env, &t.token_id);

        let holdback = 5_000i128;
        let id       = create_with_holdback(&t, 0, holdback);

        let recipient_before = token.balance(&t.recipient);
        let sender_before    = token.balance(&t.sender);

        c.claw_back_holdback(&id, &t.sender);

        assert_eq!(
            token.balance(&t.sender) - sender_before,
            holdback,
            "sender should receive exactly the holdback amount on clawback"
        );
        assert_eq!(
            token.balance(&t.recipient),
            recipient_before,
            "recipient balance must not change on clawback"
        );
    }
}
