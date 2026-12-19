// Issue #1082: composability with two streams sharing the same
// sender/recipient pair.
//
// The degenerate composition case: an external contract creates two streams
// between the exact same (sender, recipient) pair through the composability
// interface. Sender/recipient indices are keyed by a single address, so this
// pins that composing the pair does not double-count shared balances or
// collapse/duplicate index entries: each stream keeps its own deposit,
// claimable amount, and index slot, and settling one leaves the other intact.
#![cfg(test)]

extern crate std;

use crate::composability::SoroStreamComposabilityClient;
use crate::{SoroStreamContract, SoroStreamContractClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::{Client as TokenClient, StellarAssetClient},
    Address, Env,
};

fn params(nonce: u64) -> crate::types::CreateStreamParams {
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

#[test]
fn composable_same_sender_recipient_pair_does_not_double_count() {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();

    let contract_id = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token_id = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();
    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);
    StellarAssetClient::new(&env, &token_id).mint(&sender, &1_000_000);

    let admin = Address::generate(&env);
    let main = SoroStreamContractClient::new(&env, &contract_id);
    main.initialize(&admin, &soroban_sdk::String::from_str(&env, "1.0.0"));
    main.add_token_to_whitelist(&admin, &token_id);
    main.set_min_duration(&admin, &0u64);

    let token = TokenClient::new(&env, &token_id);
    let sender_before = token.balance(&sender);
    let contract_before = token.balance(&contract_id);

    // Compose two streams for the identical (sender, recipient) pair, with
    // different deposits so any double-counting or index collapse is visible.
    env.ledger().set_timestamp(1_000);
    let composable = SoroStreamComposabilityClient::new(&env, &contract_id);
    let id_a = composable.composable_create_stream(
        &sender,
        &recipient,
        &token_id,
        &10_000,
        &1_000,
        &false,
        &params(0),
    );
    let id_b = composable.composable_create_stream(
        &sender,
        &recipient,
        &token_id,
        &30_000,
        &1_000,
        &false,
        &params(1),
    );
    assert_ne!(id_a, id_b);

    // Balances: the sender is debited exactly the sum of the two deposits
    // (not either deposit twice), and the contract escrows that same sum.
    assert_eq!(sender_before - token.balance(&sender), 40_000);
    assert_eq!(token.balance(&contract_id) - contract_before, 40_000);

    // Indices: each address-keyed index lists both streams exactly once.
    for (address, as_sender) in [(&sender, true), (&recipient, false)] {
        let streams = composable.composable_get_streams_for(address, &as_sender, &0, &20);
        assert_eq!(streams.len(), 2);
        let mut deposits = 0i128;
        let mut seen_a = false;
        let mut seen_b = false;
        for stream in streams.iter() {
            assert_eq!(stream.sender, sender);
            assert_eq!(stream.recipient, recipient);
            deposits += stream.deposit;
            seen_a |= stream.id == id_a;
            seen_b |= stream.id == id_b;
        }
        assert!(seen_a && seen_b, "index must contain each stream once");
        assert_eq!(deposits, 40_000);
    }

    // Claimable amounts accrue per stream, not per (sender, recipient) pair:
    // halfway through, A has 5_000 and B has 15_000 claimable.
    env.ledger().set_timestamp(1_500);
    assert_eq!(composable.composable_get_claimable(&id_a), 5_000);
    assert_eq!(composable.composable_get_claimable(&id_b), 15_000);
    assert!(composable.composable_has_claimable(&id_a));
    assert!(composable.composable_has_claimable(&id_b));

    // Settling A pays only A's accrued amount and leaves B untouched.
    let recipient_before = token.balance(&recipient);
    composable.composable_withdraw(&id_a, &recipient);
    assert_eq!(token.balance(&recipient) - recipient_before, 5_000);
    assert_eq!(composable.composable_get_claimable(&id_a), 0);
    assert_eq!(composable.composable_get_claimable(&id_b), 15_000);
    assert_eq!(token.balance(&contract_id) - contract_before, 35_000);
}
