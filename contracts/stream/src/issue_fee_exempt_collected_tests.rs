//! Tests linking `add_fee_exempt` / `remove_fee_exempt` / `is_fee_exempt` with
//! `get_fees_collected` (issue: fee-exemption trio).
//!
//! Key invariant under test:
//!   • A withdrawal by a **fee-exempt** sender/recipient must leave
//!     `get_fees_collected(token)` **unchanged**.
//!   • A withdrawal by a **non-exempt** sender/recipient must increase
//!     `get_fees_collected(token)` by exactly the expected fee amount
//!     (fee_bps × claimable / 10_000, rounded half-up).
//!
//! Note: protocol fees are deducted from the **recipient's** claimable amount
//! on `withdraw`, not at creation time.  `get_fees_collected` tracks these
//! accumulated withdrawal fees.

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

    StellarAssetClient::new(&env, &token).mint(&sender, &2_000_000);

    let c = SoroStreamContractClient::new(&env, &contract);
    c.initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));
    c.set_min_duration(&admin, &0u64);

    TestEnv { env, contract, token, sender, recipient, admin }
}

fn client(t: &TestEnv) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&t.env, &t.contract)
}

fn fees(t: &TestEnv) -> i128 {
    client(t).get_fees_collected(&t.token)
}

fn make_stream(t: &TestEnv, nonce: u64, duration: u64, amount: i128) -> u64 {
    client(t).create_stream(
        &t.sender,
        &t.recipient,
        &t.token,
        &amount,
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

/// With no protocol fee set, `get_fees_collected` is always 0 regardless of
/// whether an address is fee-exempt.
#[test]
fn test_fees_collected_zero_when_no_fee_configured() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let stream_id = make_stream(&t, 0, 1000, 100_000);
    t.env.ledger().set_timestamp(500);
    c.withdraw(&stream_id, &t.recipient);

    assert_eq!(fees(&t), 0, "no fee should accumulate when protocol fee = 0");
}

/// A non-exempt recipient: withdrawal increases `fees_collected` by fee_bps × claimable / 10_000.
#[test]
fn test_non_exempt_withdrawal_increases_fees_collected() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Set protocol fee to 100 bps (1%).
    // Note: set_protocol_fee uses a 48-hour timelock; use set_token_fee_tier
    // for an immediate per-token fee that bypasses the timelock.
    c.set_token_fee_tier(&t.admin, &t.token, &100u32);

    let stream_id = make_stream(&t, 0, 1000, 100_000);
    // flow_rate = 100_000 / 1000 = 100 stroops/s

    // At t=500: claimable = 500 × 100 = 50_000.
    // expected_fee = ceil(50_000 × 100 / 10_000) = ceil(500) = 500.
    t.env.ledger().set_timestamp(500);
    c.withdraw(&stream_id, &t.recipient);

    let collected = fees(&t);
    assert_eq!(collected, 500, "non-exempt withdrawal should increase fees_collected by 500");
}

/// A fee-exempt recipient's withdrawal leaves `fees_collected` unchanged.
#[test]
fn test_fee_exempt_withdrawal_does_not_increase_fees_collected() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // Set 100 bps fee and exempt the recipient.
    c.set_token_fee_tier(&t.admin, &t.token, &100u32);
    c.add_fee_exempt(&t.recipient);

    assert!(c.is_fee_exempt(&t.recipient), "recipient should be fee-exempt");

    let before = fees(&t);

    let stream_id = make_stream(&t, 0, 1000, 100_000);
    t.env.ledger().set_timestamp(500);
    c.withdraw(&stream_id, &t.recipient);

    let after = fees(&t);
    assert_eq!(after, before, "fee-exempt withdrawal must not change fees_collected");
}

/// After `remove_fee_exempt` the previously exempt recipient now incurs fees.
#[test]
fn test_remove_fee_exempt_re_enables_fee_collection() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    c.set_token_fee_tier(&t.admin, &t.token, &100u32);
    c.add_fee_exempt(&t.recipient);
    c.remove_fee_exempt(&t.recipient);

    assert!(!c.is_fee_exempt(&t.recipient), "recipient should no longer be exempt");

    let stream_id = make_stream(&t, 0, 1000, 100_000);
    t.env.ledger().set_timestamp(500);
    c.withdraw(&stream_id, &t.recipient);

    // After removing exemption: 500 bps × 50_000 = 500 expected.
    let collected = fees(&t);
    assert!(collected > 0, "fees should be collected after removing exemption");
}

/// Two withdrawals from the same fee-exempt stream: neither increases `fees_collected`.
#[test]
fn test_fee_exempt_multiple_withdrawals_no_fees() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    c.set_token_fee_tier(&t.admin, &t.token, &200u32); // 2 %
    c.add_fee_exempt(&t.recipient);

    let stream_id = make_stream(&t, 0, 1000, 100_000);

    t.env.ledger().set_timestamp(300);
    c.withdraw(&stream_id, &t.recipient);
    assert_eq!(fees(&t), 0, "first exempt withdrawal: no fees");

    t.env.ledger().set_timestamp(600);
    c.withdraw(&stream_id, &t.recipient);
    assert_eq!(fees(&t), 0, "second exempt withdrawal: still no fees");
}

/// Two consecutive withdrawals from a non-exempt stream accumulate fees correctly.
#[test]
fn test_non_exempt_multiple_withdrawals_accumulate_fees() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // 100 bps = 1 %.
    c.set_token_fee_tier(&t.admin, &t.token, &100u32);

    let stream_id = make_stream(&t, 0, 1000, 100_000);
    // flow = 100 stroops/s

    // Withdraw 1 at t=200: claimable = 20_000, fee = 200.
    t.env.ledger().set_timestamp(200);
    c.withdraw(&stream_id, &t.recipient);
    assert_eq!(fees(&t), 200, "after first non-exempt withdrawal: 200 fees");

    // Withdraw 2 at t=500: claimable since last = 300 × 100 = 30_000, fee = 300.
    t.env.ledger().set_timestamp(500);
    c.withdraw(&stream_id, &t.recipient);
    assert_eq!(fees(&t), 500, "after second non-exempt withdrawal: 500 total fees");
}

/// Two streams — one exempt, one not — only the non-exempt stream contributes fees.
#[test]
fn test_mixed_exempt_and_non_exempt_streams() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    // 100 bps.
    c.set_token_fee_tier(&t.admin, &t.token, &100u32);

    // Stream A: exempt recipient.
    let exempt_recipient = Address::generate(&t.env);
    c.add_fee_exempt(&exempt_recipient);

    // Stream B: non-exempt (default) recipient.
    let non_exempt_recipient = Address::generate(&t.env);

    // Helper: create a stream with a custom recipient.
    let make_custom = |nonce: u64, recipient: &Address| -> u64 {
        SoroStreamContractClient::new(&t.env, &t.contract).create_stream(
            &t.sender,
            recipient,
            &t.token,
            &100_000i128,
            &1000u64,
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
    };

    let stream_a = make_custom(0, &exempt_recipient);
    let stream_b = make_custom(1, &non_exempt_recipient);

    t.env.ledger().set_timestamp(500);
    c.withdraw(&stream_a, &exempt_recipient);
    // fees_collected must still be 0 after the exempt withdrawal.
    assert_eq!(fees(&t), 0, "exempt stream withdrawal must not increase fees_collected");

    c.withdraw(&stream_b, &non_exempt_recipient);
    // Non-exempt: claimable = 50_000, fee = 500.
    assert_eq!(fees(&t), 500, "non-exempt stream must contribute 500 to fees_collected");
}

/// `add_fee_exempt` is idempotent — adding the same address twice does not error
/// and `is_fee_exempt` returns true.
#[test]
fn test_add_fee_exempt_idempotent() {
    let t = setup();
    let c = client(&t);
    c.add_fee_exempt(&t.recipient);
    c.add_fee_exempt(&t.recipient); // second call must not panic
    assert!(c.is_fee_exempt(&t.recipient));
}

/// `remove_fee_exempt` on an address that was never exempted is a no-op.
#[test]
fn test_remove_fee_exempt_non_exempt_address_no_op() {
    let t = setup();
    let c = client(&t);
    let stranger = Address::generate(&t.env);
    c.remove_fee_exempt(&stranger); // must not panic
    assert!(!c.is_fee_exempt(&stranger));
}
