//! Tests documenting delegate state after `transfer_sender` and `transfer_recipient`.
//!
//! Key findings:
//! - `transfer_sender` calls `remove_delegate` internally, clearing the sender-side
//!   management delegate.
//! - `transfer_recipient` does NOT clear the recipient-side withdrawal delegate
//!   set via `delegate_stream`. That delegate address remains readable via
//!   `get_recipient_delegate` after the transfer.

#![cfg(test)]

use crate::{errors::StreamError, SoroStreamContract, SoroStreamContractClient};
use crate::types::CreateStreamParams;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env, String,
};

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
    env.ledger().set_timestamp(0);

    let contract_id = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token_id = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);
    StellarAssetClient::new(&env, &token_id).mint(&sender, &10_000_000);

    let admin = Address::generate(&env);
    let c = SoroStreamContractClient::new(&env, &contract_id);
    c.initialize(&admin, &String::from_str(&env, "1.0.0"));
    c.set_min_duration(&admin, &0u64);
    c.add_token_to_whitelist(&admin, &token_id);

    TestEnv { env, contract_id, token_id, sender, recipient }
}

fn client(t: &TestEnv) -> SoroStreamContractClient<'_> {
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

fn create_stream(t: &TestEnv, c: &SoroStreamContractClient<'_>, nonce: u64) -> u64 {
    c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &1_000_000i128,
        &1_000u64,
        &false,
        &params(nonce),
    )
}

#[test]
fn transfer_sender_clears_sender_delegate() {
    let t = setup();
    let c = client(&t);
    let id = create_stream(&t, &c, 1);

    let delegate = Address::generate(&t.env);
    c.set_delegate(&t.sender, &id, &delegate);
    assert_eq!(
        c.get_delegate(&id),
        Some(delegate.clone()),
        "delegate should be set before transfer"
    );

    let new_sender = Address::generate(&t.env);
    c.transfer_sender(&id, &t.sender, &new_sender);

    assert_eq!(
        c.get_delegate(&id),
        None,
        "sender delegate must be cleared after transfer_sender"
    );
}

#[test]
fn transfer_sender_old_delegate_cannot_cancel() {
    let t = setup();
    let c = client(&t);
    let id = create_stream(&t, &c, 2);

    let delegate = Address::generate(&t.env);
    c.set_delegate(&t.sender, &id, &delegate);

    let new_sender = Address::generate(&t.env);
    c.transfer_sender(&id, &t.sender, &new_sender);

    let result = c.try_cancel_stream(&id, &delegate);
    assert_eq!(
        result,
        Err(Ok(StreamError::NotAuthorized)),
        "old delegate must not be able to cancel after sender transfer"
    );
}

#[test]
fn transfer_recipient_does_not_clear_recipient_delegate() {
    let t = setup();
    let c = client(&t);
    let id = create_stream(&t, &c, 3);

    let rd = Address::generate(&t.env);
    c.delegate_stream(&id, &rd);
    assert_eq!(
        c.get_recipient_delegate(&id),
        Some(rd.clone()),
        "recipient delegate should be set before transfer"
    );

    let new_recipient = Address::generate(&t.env);
    c.transfer_recipient(&id, &t.recipient, &new_recipient);

    // Confirmed behaviour: transfer_recipient does not clear the recipient delegate.
    assert_eq!(
        c.get_recipient_delegate(&id),
        Some(rd.clone()),
        "recipient delegate must remain unchanged after transfer_recipient"
    );
}
