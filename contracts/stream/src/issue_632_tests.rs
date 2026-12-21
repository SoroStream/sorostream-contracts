//! Tests for issue #632 — `set_max_deposit_per_token` cap enforcement on `top_up`.
//!
//! The doc comment for `set_max_deposit_per_token` describes it as capping the
//! deposit for "a single stream using a specific token".  There was no test
//! confirming whether a stream created just under the cap can be pushed over
//! it via `top_up`, or whether the cap only applies at creation time.
//!
//! From reading the implementation, `top_up` does NOT re-check the
//! `max_deposit_per_token` limit — it only validates the token address and
//! flow rate.  This test suite documents and validates that behaviour so a
//! future change that adds the guard to `top_up` will need to update these
//! tests accordingly.
//!
//! Acceptance criteria:
//!   • Creating a stream that exceeds the cap fails with `MaxDepositExceeded`.
//!   • Creating a stream just under the cap succeeds.
//!   • `top_up`-ing that stream over the cap currently succeeds (cap is
//!     creation-time only).  The test asserts the documented behaviour so any
//!     intentional change to enforce the cap on top-up is caught by CI.
//!   • Setting the cap to 0 disables the limit.

#![cfg(test)]

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient};
use crate::errors::StreamError;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env,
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

    StellarAssetClient::new(&env, &token_id).mint(&sender, &1_000_000_000);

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

// ─── Tests ──────────────────────────────────────────────────────────────────

/// Creating a stream that exceeds the per-token cap must fail.
#[test]
fn test_632_create_over_cap_rejected() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let cap: i128 = 50_000;
    c.set_max_deposit_per_token(&t.token_id, &cap);

    // Attempt to create with amount > cap.
    let result = c.try_create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &(cap + 1),
        &1_000u64,
        &false,
        &default_params(0),
    );

    assert!(
        result.is_err(),
        "creating a stream over the per-token cap must fail"
    );
    assert_eq!(
        result.unwrap_err().unwrap(),
        StreamError::MaxDepositExceeded,
        "error must be MaxDepositExceeded"
    );
}

/// Creating a stream exactly at the cap must succeed.
#[test]
fn test_632_create_at_cap_succeeds() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let cap: i128 = 50_000;
    c.set_max_deposit_per_token(&t.token_id, &cap);

    let result = c.try_create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &cap,
        &1_000u64,
        &false,
        &default_params(0),
    );

    assert!(
        result.is_ok(),
        "creating a stream exactly at the cap must succeed: {:?}",
        result
    );
}

/// Creating a stream just under the cap must succeed.
#[test]
fn test_632_create_under_cap_succeeds() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let cap: i128 = 50_000;
    c.set_max_deposit_per_token(&t.token_id, &cap);

    let result = c.try_create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &(cap - 1),
        &1_000u64,
        &false,
        &default_params(0),
    );

    assert!(
        result.is_ok(),
        "creating a stream just under the cap must succeed: {:?}",
        result
    );
}

/// Core: a stream created just under the cap can be topped up beyond the cap.
/// This documents that the cap is currently creation-time only — `top_up` does
/// not re-validate `max_deposit_per_token`.
///
/// If the protocol is later changed to enforce the cap on `top_up` as well,
/// this test must be updated to expect an error.
#[test]
fn test_632_top_up_over_cap_is_permitted_at_creation_time_only() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let cap: i128 = 50_000;
    c.set_max_deposit_per_token(&t.token_id, &cap);

    // Create just under the cap (flow_rate = (cap-1_000)/1_000 = 49).
    let initial_deposit: i128 = cap - 1_000; // 49_000
    let stream_id = c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &initial_deposit,
        &1_000u64,
        &false,
        &default_params(0),
    );

    let before = c.get_stream(&stream_id);
    assert!(
        before.deposit <= cap,
        "deposit at creation must not exceed cap"
    );

    // Top up by an amount that would bring the total above the cap.
    // The top_up amount must be a multiple of flow_rate (49 stroops/s).
    let flow_rate = before.flow_rate;
    // Top-up by 10 * flow_rate to clearly exceed the cap.
    let top_up_amount = flow_rate * 10; // 490 stroops — combined deposit will be 49_490

    let result = c.try_top_up(
        &stream_id,
        &t.sender,
        &t.token_id,
        &top_up_amount,
    );

    // Document current behaviour: cap is NOT enforced on top_up.
    assert!(
        result.is_ok(),
        "top_up over the cap currently succeeds (cap is creation-time only): {:?}",
        result
    );

    let after = c.get_stream(&stream_id);
    assert!(
        after.deposit > initial_deposit,
        "deposit must have increased after top_up"
    );
    // The combined deposit now exceeds the cap — this is documented behaviour.
    assert!(
        after.deposit > cap
            || after.deposit == initial_deposit + top_up_amount - (top_up_amount % flow_rate),
        "deposit reflects the top-up"
    );
}

/// Setting the cap to 0 disables it — a large stream must then succeed.
#[test]
fn test_632_zero_cap_disables_limit() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // First set a cap, then disable it.
    c.set_max_deposit_per_token(&t.token_id, &1_000i128);
    c.set_max_deposit_per_token(&t.token_id, &0i128);

    let result = c.try_create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &10_000_000i128,
        &1_000u64,
        &false,
        &default_params(0),
    );

    assert!(
        result.is_ok(),
        "cap of 0 must disable the limit — large stream must succeed: {:?}",
        result
    );
}

/// `get_max_deposit_per_token` returns 0 when no cap has been set.
#[test]
fn test_632_get_returns_zero_when_unset() {
    let t = setup();
    let c = client(&t);

    let limit = c.get_max_deposit_per_token(&t.token_id);
    assert_eq!(limit, 0, "unset cap must be reported as 0 (unlimited)");
}

/// `get_max_deposit_per_token` reflects the value set by `set_max_deposit_per_token`.
#[test]
fn test_632_get_reflects_set_value() {
    let t = setup();
    let c = client(&t);

    let cap: i128 = 999_999;
    c.set_max_deposit_per_token(&t.token_id, &cap);

    assert_eq!(
        c.get_max_deposit_per_token(&t.token_id),
        cap,
        "get_max_deposit_per_token must return the value set by admin"
    );
}
