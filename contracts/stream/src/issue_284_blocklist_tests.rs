//! Tests for `add_to_blocklist` / `is_blocked` (issue #284) — symmetric enforcement.
//!
//! The requirement under test: a blocked address must be rejected **both** when
//! it attempts to create a stream as the **sender** AND when another address
//! tries to create a stream with the blocked address as the **recipient**.
//!
//! Additionally tests:
//!   • `is_blocked` returns the correct state before and after blocking.
//!   • `remove_from_blocklist` lifts the restriction in both directions.
//!   • Blocking one party does not affect the other unrelated party.

extern crate std;

use crate::{SoroStreamContract, SoroStreamContractClient, StreamError};
use crate::types::CreateStreamParams;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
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

    // Mint enough for several stream creation attempts.
    StellarAssetClient::new(&env, &token).mint(&sender, &1_000_000);

    let c = SoroStreamContractClient::new(&env, &contract);
    c.initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));
    c.set_min_duration(&admin, &0u64);

    TestEnv { env, contract, token, sender, recipient, admin }
}

fn client(t: &TestEnv) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&t.env, &t.contract)
}

fn try_create(t: &TestEnv, sender: &Address, recipient: &Address, nonce: u64)
    -> Result<u64, soroban_sdk::InvokeError<StreamError>>
{
    client(t).try_create_stream(
        sender,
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
}

// ── is_blocked state tests ───────────────────────────────────────────────────

/// A fresh address is not blocked.
#[test]
fn test_is_blocked_returns_false_for_new_address() {
    let t = setup();
    let c = client(&t);
    let addr = Address::generate(&t.env);
    assert!(!c.is_blocked(&addr), "new address must not be blocked");
}

/// After `add_to_blocklist` the address is blocked.
#[test]
fn test_is_blocked_returns_true_after_add() {
    let t = setup();
    let c = client(&t);
    c.add_to_blocklist(&t.recipient);
    assert!(c.is_blocked(&t.recipient), "address must be blocked after add_to_blocklist");
}

/// After `remove_from_blocklist` the address is no longer blocked.
#[test]
fn test_is_blocked_returns_false_after_remove() {
    let t = setup();
    let c = client(&t);
    c.add_to_blocklist(&t.recipient);
    c.remove_from_blocklist(&t.recipient);
    assert!(!c.is_blocked(&t.recipient), "address must not be blocked after remove_from_blocklist");
}

// ── Symmetric enforcement on create_stream ───────────────────────────────────

/// A blocked address is rejected when it tries to send a stream (as sender).
#[test]
fn test_blocked_sender_cannot_create_stream() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    c.add_to_blocklist(&t.sender);

    let result = try_create(&t, &t.sender, &t.recipient, 0);
    assert_eq!(
        result,
        Err(Ok(StreamError::NotAuthorized)),
        "blocked sender must be rejected on create_stream"
    );
}

/// A blocked address is rejected when it is specified as a recipient.
#[test]
fn test_blocked_recipient_cannot_receive_stream() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    c.add_to_blocklist(&t.recipient);

    let result = try_create(&t, &t.sender, &t.recipient, 0);
    assert_eq!(
        result,
        Err(Ok(StreamError::NotAuthorized)),
        "blocked recipient must be rejected on create_stream"
    );
}

/// Both sender and recipient blocked: still returns NotAuthorized (not some other error).
#[test]
fn test_both_sender_and_recipient_blocked() {
    let t = setup();
    let c = client(&t);

    c.add_to_blocklist(&t.sender);
    c.add_to_blocklist(&t.recipient);

    let result = try_create(&t, &t.sender, &t.recipient, 0);
    assert_eq!(
        result,
        Err(Ok(StreamError::NotAuthorized)),
        "both blocked must still return NotAuthorized"
    );
}

/// After unblocking the sender, it can create a stream again.
#[test]
fn test_unblocked_sender_can_create_stream() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    c.add_to_blocklist(&t.sender);
    c.remove_from_blocklist(&t.sender);

    let result = try_create(&t, &t.sender, &t.recipient, 0);
    assert!(result.is_ok(), "unblocked sender must be able to create a stream");
}

/// After unblocking the recipient, streams can be created with them as recipient.
#[test]
fn test_unblocked_recipient_can_receive_stream() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    c.add_to_blocklist(&t.recipient);
    c.remove_from_blocklist(&t.recipient);

    let result = try_create(&t, &t.sender, &t.recipient, 0);
    assert!(result.is_ok(), "unblocked recipient must be able to receive a stream");
}

/// Blocking the sender does not affect an unrelated third-party sender.
#[test]
fn test_blocking_one_sender_does_not_affect_another() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let other_sender = Address::generate(&t.env);
    StellarAssetClient::new(&t.env, &t.token).mint(&other_sender, &1_000_000);

    c.add_to_blocklist(&t.sender);

    // other_sender is not blocked and should succeed.
    let result = try_create(&t, &other_sender, &t.recipient, 1);
    assert!(
        result.is_ok(),
        "blocking one sender must not affect a different unblocked sender"
    );
}

/// Blocking the recipient does not prevent other recipients from receiving streams.
#[test]
fn test_blocking_one_recipient_does_not_affect_another() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let other_recipient = Address::generate(&t.env);

    c.add_to_blocklist(&t.recipient);

    let result = try_create(&t, &t.sender, &other_recipient, 1);
    assert!(
        result.is_ok(),
        "blocking one recipient must not affect a different unblocked recipient"
    );
}

/// A blocked address cannot be used in `batch_create_stream` as any recipient.
#[test]
fn test_blocked_recipient_in_batch_create_rejected() {
    let t = setup();
    let c = client(&t);
    t.env.ledger().set_timestamp(0);

    let good_recipient = Address::generate(&t.env);
    c.add_to_blocklist(&t.recipient);

    // Attempt a batch that includes the blocked recipient.
    let recipients = soroban_sdk::vec![&t.env, good_recipient.clone(), t.recipient.clone()];
    let amounts = soroban_sdk::vec![&t.env, 100_000i128, 100_000i128];
    let tokens = soroban_sdk::vec![&t.env, t.token.clone(), t.token.clone()];
    let lock_untils = soroban_sdk::vec![&t.env, 0u64, 0u64];

    let result = c.try_batch_create_stream(
        &t.sender,
        &recipients,
        &amounts,
        &tokens,
        &1000u64,
        &false,
        &None::<u32>,
        &lock_untils,
        &0u64,
        &false,
    );
    assert!(
        result.is_err(),
        "batch_create_stream with a blocked recipient must fail"
    );
}

/// `add_to_blocklist` is idempotent — adding the same address twice does not error.
#[test]
fn test_add_to_blocklist_idempotent() {
    let t = setup();
    let c = client(&t);
    c.add_to_blocklist(&t.recipient);
    c.add_to_blocklist(&t.recipient); // second call must not panic
    assert!(c.is_blocked(&t.recipient));
}

/// `remove_from_blocklist` on a never-blocked address is a no-op.
#[test]
fn test_remove_from_blocklist_non_blocked_no_op() {
    let t = setup();
    let c = client(&t);
    let stranger = Address::generate(&t.env);
    c.remove_from_blocklist(&stranger); // must not panic
    assert!(!c.is_blocked(&stranger));
}
