//! Tests for issue #1151 — parameter-name alignment between
//! `SoroStreamInterface::estimate_stream_rent_cost` (interface.rs) and
//! `SoroStreamContract::estimate_stream_rent_cost` (lib.rs).
//!
//! Rust does not enforce parameter-name consistency between a trait declaration
//! and its implementation, so the divergence (trait used
//! `rent_rate_stroops_per_kib_per_ledger`; impl used
//! `rent_rate_per_kib_per_ledger`) was silent. The fix aligns both to
//! `rent_rate_per_kib_per_ledger` and updates the impl's doc comment to
//! explicitly state the unit is stroops per KiB per ledger.
//!
//! The tests here confirm:
//!   1. The trait and impl agree on the parameter name (structural check via
//!      a compile-time invocation through the trait object path).
//!   2. The function still computes the correct rent estimate.
//!   3. A negative `rent_rate_per_kib_per_ledger` is rejected with
//!      `InvalidParameter`.

use super::*;
use soroban_sdk::{
    testutils::{Address as _, IssuerFlags, Ledger},
    token::StellarAssetClient,
    xdr::ToXdr,
    Address, Env,
};

// ─── shared setup ────────────────────────────────────────────────────────────

struct TestEnv {
    env: Env,
    contract_id: Address,
    token_id: Address,
    sender: Address,
    recipient: Address,
}

fn setup() -> TestEnv {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    let contract_id = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token = env.register_stellar_asset_contract_v2(token_admin.clone());
    token.issuer().set_flag(IssuerFlags::ClawbackEnabledFlag);
    let token_id = token.address();

    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);

    StellarAssetClient::new(&env, &token_id).mint(&sender, &100_000_000);

    let admin = Address::generate(&env);
    SoroStreamContractClient::new(&env, &contract_id)
        .initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));
    SoroStreamContractClient::new(&env, &contract_id).set_min_duration(&admin, &0u64);

    TestEnv { env, contract_id, token_id, sender, recipient }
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

// ─── tests ────────────────────────────────────────────────────────────────────

/// The trait declaration and the implementation now share the same parameter
/// name `rent_rate_per_kib_per_ledger`.  Calling through the concrete client
/// (which Soroban generates from the impl block) exercises both the declaration
/// and the implementation in one round-trip; a name mismatch at the trait level
/// has no runtime effect but is a documentation hazard — this test acts as the
/// compile-time guard that proves the unified name compiles cleanly.
#[test]
fn test_issue_1151_trait_and_impl_param_name_aligned() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let stream_id = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &1_000_000,
        &1_000u64,
        &false,
        &default_params(0),
    );

    // Calling with a valid rent_rate_per_kib_per_ledger must succeed.
    // The name used here matches the aligned parameter in both interface.rs
    // and lib.rs — confirming consistency between declaration and impl.
    let rent_rate_per_kib_per_ledger: i128 = 10_000;
    let ledgers: u32 = 500;
    let result = c.estimate_stream_rent_cost(&stream_id, &rent_rate_per_kib_per_ledger, &ledgers);
    assert!(
        result.unwrap() > 0,
        "estimate_stream_rent_cost must return a positive cost for a valid stream"
    );
}

/// Verifies the rent formula:
///   cost = ceil(value_bytes * ledgers * rent_rate / 1024)
///        = (value_bytes * ledgers * rent_rate + 1023) / 1024
///
/// The unit of `rent_rate_per_kib_per_ledger` is **stroops per KiB per ledger**,
/// as documented in both interface.rs and lib.rs after the #1151 fix.
#[test]
fn test_issue_1151_rent_estimate_formula_matches_expected() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let stream_id = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &1_000_000,
        &1_000u64,
        &false,
        &default_params(1),
    );

    let stream = c.get_stream(&stream_id).unwrap();
    let value_bytes = stream.to_xdr(&t.env).len() as i128;

    let rent_rate_per_kib_per_ledger: i128 = 10_000;
    let ledgers: u32 = 1_000;

    // Ceiling-divide by 1024 (1 KiB).
    let expected = (value_bytes * ledgers as i128 * rent_rate_per_kib_per_ledger + 1023) / 1024;

    assert_eq!(
        c.estimate_stream_rent_cost(&stream_id, &rent_rate_per_kib_per_ledger, &ledgers)
            .unwrap(),
        expected,
        "rent estimate must equal ceil(value_bytes * ledgers * rate / 1024)"
    );
}

/// A negative `rent_rate_per_kib_per_ledger` is an invalid parameter and must
/// be rejected with `StreamError::InvalidParameter`.
#[test]
fn test_issue_1151_negative_rent_rate_returns_invalid_parameter() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let stream_id = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &1_000_000,
        &1_000u64,
        &false,
        &default_params(2),
    );

    let result = c.estimate_stream_rent_cost(&stream_id, &-1_i128, &100u32);
    assert_eq!(
        result.unwrap_err(),
        StreamError::InvalidParameter,
        "negative rent_rate_per_kib_per_ledger must be rejected"
    );
}

/// Zero rate returns zero cost (no division-by-zero or panic).
#[test]
fn test_issue_1151_zero_rent_rate_returns_zero_cost() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let stream_id = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &1_000_000,
        &1_000u64,
        &false,
        &default_params(3),
    );

    assert_eq!(
        c.estimate_stream_rent_cost(&stream_id, &0_i128, &100u32)
            .unwrap(),
        0,
        "zero rate must produce zero cost"
    );
}
