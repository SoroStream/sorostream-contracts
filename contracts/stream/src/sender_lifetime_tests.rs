// sender_lifetime_tests.rs
//
// Issue: get_sender_lifetime_count / is_sender_promoted increments only on
// every stream-creation entry point, not just create_stream.
//
// Tests:
//  1. create_stream increments lifetime count.
//  2. create_stream_scheduled increments lifetime count.
//  3. create_stream_with_curve increments lifetime count.
//  4. create_stream_with_milestones increments lifetime count.
//  5. batch_create_stream increments lifetime count once per stream created.
//  6. is_sender_promoted flips when lifetime count crosses the threshold.
//  7. Counts across two senders are independent.
#![cfg(test)]

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, BytesN, Env, Vec,
};
use crate::types::{CreateStreamParams, VestingCurve};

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
/// create_stream increments the sender lifetime count.
#[test]
fn test_create_stream_increments_lifetime_count() {
    let t = setup();
    let c = client(&t);

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 0);

    let recipient = Address::generate(&t.env);
    c.create_stream(&t.sender, &recipient, &t.token_id, &10_000, &1_000, &false, &params(0));

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 1);

    // A second creation should bring it to 2.
    let recipient2 = Address::generate(&t.env);
    c.create_stream(&t.sender, &recipient2, &t.token_id, &10_000, &1_000, &false, &params(1));

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 2);
}

// ── Test 2 ─────────────────────────────────────────────────────────────────────
/// create_stream_scheduled increments the sender lifetime count.
#[test]
fn test_create_stream_scheduled_increments_lifetime_count() {
    let t = setup();
    let c = client(&t);

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 0);

    let recipient  = Address::generate(&t.env);
    let start_time = 2_000u64; // future relative to timestamp 1_000
    c.create_stream_scheduled(
        &t.sender, &recipient, &t.token_id,
        &10_000, &1_000,
        &start_time, &0u64, &0u64,
        &false, &None::<u32>,
    );

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 1);
}

// ── Test 3 ─────────────────────────────────────────────────────────────────────
/// create_stream_with_curve increments the sender lifetime count.
#[test]
fn test_create_stream_with_curve_increments_lifetime_count() {
    let t = setup();
    let c = client(&t);

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 0);

    let recipient = Address::generate(&t.env);
    c.create_stream_with_curve(
        &t.sender, &recipient, &t.token_id,
        &10_000, &1_000,
        &0u64, &0u64,
        &false, &0u64, &false,
        &VestingCurve::Linear,
    );

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 1);
}

// ── Test 4 ─────────────────────────────────────────────────────────────────────
/// create_stream_with_milestones increments the sender lifetime count.
#[test]
fn test_create_stream_with_milestones_increments_lifetime_count() {
    let t = setup();
    let c = client(&t);

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 0);

    let recipient = Address::generate(&t.env);
    let desc_hash = BytesN::<32>::from_array(&t.env, &[0u8; 32]);
    let mut milestones = Vec::new(&t.env);
    milestones.push_back((10_000i128, 2_000u64, desc_hash));

    c.create_stream_with_milestones(
        &t.sender, &recipient, &t.token_id,
        &10_000, &milestones,
        &0u64, &0u64, &false,
    );

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 1);
}

// ── Test 5 ─────────────────────────────────────────────────────────────────────
/// batch_create_stream increments lifetime count once per stream in the batch.
#[test]
fn test_batch_create_stream_increments_lifetime_count() {
    let t = setup();
    let c = client(&t);

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 0);

    let r1 = Address::generate(&t.env);
    let r2 = Address::generate(&t.env);
    let r3 = Address::generate(&t.env);

    let mut recipients  = Vec::new(&t.env);
    let mut amounts     = Vec::new(&t.env);
    let mut tokens      = Vec::new(&t.env);
    let mut lock_untils = Vec::new(&t.env);
    for r in [&r1, &r2, &r3] {
        recipients.push_back(r.clone());
        amounts.push_back(10_000i128);
        tokens.push_back(t.token_id.clone());
        lock_untils.push_back(0u64);
    }

    // batch nonce for a fresh sender starts at 0
    c.batch_create_stream(
        &t.sender,
        &recipients,
        &amounts,
        &tokens,
        &1_000u64,  // duration_seconds
        &false,
        &None,
        &lock_untils,
        &0u64,      // nonce
        &false,
    );

    // 3 streams created → lifetime count should be 3
    assert_eq!(c.get_sender_lifetime_count(&t.sender), 3);
}

// ── Test 6 ─────────────────────────────────────────────────────────────────────
/// is_sender_promoted flips when the lifetime count reaches the threshold,
/// regardless of which creation path was used (uses create_stream_scheduled
/// to demonstrate a non-primary path).
#[test]
fn test_promotion_via_scheduled_creation() {
    let t = setup();
    let c = client(&t);

    // Lower threshold to 3 for speed.
    c.set_sender_promotion_threshold(&3u32);
    assert!(!c.is_sender_promoted(&t.sender));

    // Create 2 scheduled streams — not yet promoted.
    for nonce in 0u64..2 {
        let recipient  = Address::generate(&t.env);
        let start_time = 2_000u64 + nonce * 2_000;
        c.create_stream_scheduled(
            &t.sender, &recipient, &t.token_id,
            &10_000, &1_000,
            &start_time, &0u64, &nonce,
            &false, &None::<u32>,
        );
    }
    assert_eq!(c.get_sender_lifetime_count(&t.sender), 2);
    assert!(!c.is_sender_promoted(&t.sender));

    // Third creation crosses the threshold.
    let recipient  = Address::generate(&t.env);
    c.create_stream_scheduled(
        &t.sender, &recipient, &t.token_id,
        &10_000, &1_000,
        &8_000u64, &0u64, &2u64,
        &false, &None::<u32>,
    );
    assert_eq!(c.get_sender_lifetime_count(&t.sender), 3);
    assert!(c.is_sender_promoted(&t.sender), "should be promoted after reaching threshold");
}

// ── Test 7 ─────────────────────────────────────────────────────────────────────
/// Lifetime counts for two distinct senders are independent.
#[test]
fn test_lifetime_counts_are_per_sender() {
    let t = setup();
    let c = client(&t);

    let sender2 = Address::generate(&t.env);
    StellarAssetClient::new(&t.env, &t.token_id).mint(&sender2, &1_000_000_000);

    // sender creates 2 streams, sender2 creates 1.
    for nonce in 0u64..2 {
        let r = Address::generate(&t.env);
        c.create_stream(&t.sender, &r, &t.token_id, &10_000, &1_000, &false, &params(nonce));
    }
    let r = Address::generate(&t.env);
    c.create_stream(&sender2, &r, &t.token_id, &10_000, &1_000, &false, &params(0));

    assert_eq!(c.get_sender_lifetime_count(&t.sender), 2);
    assert_eq!(c.get_sender_lifetime_count(&sender2), 1);
}
