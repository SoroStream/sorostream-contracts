//! Tests confirming that `query_streams` combines multiple filter fields with AND
//! logic — a stream must satisfy ALL specified criteria to be returned, not just one.

#![cfg(test)]

use crate::{SoroStreamContract, SoroStreamContractClient};
use crate::types::{CreateStreamParams, StreamQueryFilter, StreamStatus};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env, String,
};

struct TestEnv {
    env: Env,
    contract_id: Address,
    token1: Address,
    token2: Address,
    sender1: Address,
    sender2: Address,
    recipient1: Address,
    recipient2: Address,
}

fn setup() -> TestEnv {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();
    env.ledger().set_timestamp(1_000);

    let contract_id = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token1 = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();
    let token2 = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    let sender1 = Address::generate(&env);
    let sender2 = Address::generate(&env);
    let recipient1 = Address::generate(&env);
    let recipient2 = Address::generate(&env);
    let admin = Address::generate(&env);

    StellarAssetClient::new(&env, &token1).mint(&sender1, &10_000_000);
    StellarAssetClient::new(&env, &token1).mint(&sender2, &10_000_000);
    StellarAssetClient::new(&env, &token2).mint(&sender1, &10_000_000);
    StellarAssetClient::new(&env, &token2).mint(&sender2, &10_000_000);

    let c = SoroStreamContractClient::new(&env, &contract_id);
    c.initialize(&admin, &String::from_str(&env, "1.0.0"));
    c.set_min_duration(&admin, &0u64);
    c.add_token_to_whitelist(&admin, &token1);
    c.add_token_to_whitelist(&admin, &token2);

    TestEnv { env, contract_id, token1, token2, sender1, sender2, recipient1, recipient2 }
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

/// Creates the population used by all filter tests.
///
/// | Label | sender  | recipient  | token  | final status |
/// |-------|---------|------------|--------|--------------|
/// | A     | sender1 | recipient1 | token1 | Active       |
/// | B     | sender1 | recipient2 | token1 | Active       |
/// | C     | sender2 | recipient1 | token2 | Cancelled    |
fn make_population(t: &TestEnv, c: &SoroStreamContractClient<'_>) -> (u64, u64, u64) {
    let id_a = c.create_stream(
        &t.sender1, &t.recipient1, &t.token1,
        &100_000i128, &1_000u64, &false, &params(1),
    );
    let id_b = c.create_stream(
        &t.sender1, &t.recipient2, &t.token1,
        &100_000i128, &1_000u64, &false, &params(2),
    );
    let id_c = c.create_stream(
        &t.sender2, &t.recipient1, &t.token2,
        &100_000i128, &1_000u64, &false, &params(3),
    );
    c.cancel_stream(&id_c, &t.sender2);
    (id_a, id_b, id_c)
}

fn stream_ids(result: &soroban_sdk::Vec<crate::types::Stream>) -> std::vec::Vec<u64> {
    let mut ids = std::vec::Vec::new();
    for s in result.iter() {
        ids.push(s.id);
    }
    ids
}

#[test]
fn query_sender_plus_active_status() {
    let t = setup();
    let c = client(&t);
    let (id_a, id_b, id_c) = make_population(&t, &c);

    let filter = StreamQueryFilter {
        filter_by_status: true,
        status: StreamStatus::Active,
        asset: None,
        sender: Some(t.sender1.clone()),
        recipient: None,
    };
    let result = c.query_streams(&filter, &0u32, &20u32);
    let ids = stream_ids(&result);

    assert!(ids.contains(&id_a), "stream A must be in results");
    assert!(ids.contains(&id_b), "stream B must be in results");
    assert!(!ids.contains(&id_c), "stream C must NOT be in results (Cancelled + wrong sender)");
}

#[test]
fn query_recipient_plus_asset() {
    let t = setup();
    let c = client(&t);
    let (id_a, id_b, id_c) = make_population(&t, &c);

    let filter = StreamQueryFilter {
        filter_by_status: false,
        status: StreamStatus::Active,
        asset: Some(t.token1.clone()),
        sender: None,
        recipient: Some(t.recipient1.clone()),
    };
    let result = c.query_streams(&filter, &0u32, &20u32);
    let ids = stream_ids(&result);

    assert_eq!(ids.len(), 1, "only A satisfies recipient1 AND token1");
    assert!(ids.contains(&id_a), "stream A must be in results");
    assert!(!ids.contains(&id_b), "stream B has recipient2, must be excluded");
    assert!(!ids.contains(&id_c), "stream C has token2, must be excluded");
}

#[test]
fn query_all_four_filters() {
    let t = setup();
    let c = client(&t);
    let (id_a, id_b, id_c) = make_population(&t, &c);

    let filter = StreamQueryFilter {
        filter_by_status: true,
        status: StreamStatus::Active,
        asset: Some(t.token1.clone()),
        sender: Some(t.sender1.clone()),
        recipient: Some(t.recipient1.clone()),
    };
    let result = c.query_streams(&filter, &0u32, &20u32);
    let ids = stream_ids(&result);

    assert_eq!(ids.len(), 1, "only A satisfies all four criteria simultaneously");
    assert!(ids.contains(&id_a), "stream A must be in results");
    assert!(!ids.contains(&id_b), "stream B must not be in results");
    assert!(!ids.contains(&id_c), "stream C must not be in results");
}

#[test]
fn query_no_or_logic_mismatch() {
    let t = setup();
    let c = client(&t);
    let _ = make_population(&t, &c);

    let filter = StreamQueryFilter {
        filter_by_status: false,
        status: StreamStatus::Active,
        asset: Some(t.token2.clone()),
        sender: Some(t.sender1.clone()),
        recipient: Some(t.recipient2.clone()),
    };
    let result = c.query_streams(&filter, &0u32, &20u32);

    assert_eq!(
        result.len(), 0,
        "no stream satisfies all three criteria — OR logic must NOT apply"
    );
}

#[test]
fn query_status_false_ignores_status() {
    let t = setup();
    let c = client(&t);
    let (_id_a, _id_b, id_c) = make_population(&t, &c);

    let filter = StreamQueryFilter {
        filter_by_status: false,
        status: StreamStatus::Active,
        asset: None,
        sender: Some(t.sender2.clone()),
        recipient: None,
    };
    let result = c.query_streams(&filter, &0u32, &20u32);
    let ids = stream_ids(&result);

    assert!(ids.contains(&id_c), "stream C (Cancelled) must appear when filter_by_status=false");
}
