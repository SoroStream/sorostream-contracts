//! Tests confirming `simulate_claimable` returns exactly 0 for query times at
//! or before the cliff, and a positive value just past the cliff — with no
//! panics or errors for any boundary input including times before stream start.

#![cfg(test)]

use crate::{SoroStreamContract, SoroStreamContractClient};
use crate::types::CreateStreamParams;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env, String,
};

const DEPOSIT: i128 = 10_000;
const DURATION: u64 = 1_000;
const CLIFF_SECONDS: u64 = 200;
const START_TIME: u64 = 1_000;
const CLIFF_TIME: u64 = START_TIME + CLIFF_SECONDS; // 1_200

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
    env.ledger().set_timestamp(START_TIME);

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

fn create_stream_with_cliff(t: &TestEnv, c: &SoroStreamContractClient<'_>) -> u64 {
    c.create_stream(
        &t.sender,
        &t.recipient,
        &t.token_id,
        &DEPOSIT,
        &DURATION,
        &false,
        &CreateStreamParams {
            cliff_seconds: CLIFF_SECONDS,
            nonce: 1,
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
        },
    )
}

#[test]
fn simulate_before_start_time() {
    let t = setup();
    let c = client(&t);
    let id = create_stream_with_cliff(&t, &c);

    let result = c.simulate_claimable(&id, &(START_TIME - 1));

    assert!(result.is_ok(), "simulate_claimable must not return Err before start_time");
    assert_eq!(result.unwrap(), 0, "claimable must be 0 before start_time");
}

#[test]
fn simulate_at_start_time() {
    let t = setup();
    let c = client(&t);
    let id = create_stream_with_cliff(&t, &c);

    let result = c.simulate_claimable(&id, &START_TIME);

    assert!(result.is_ok(), "simulate_claimable must not return Err at start_time");
    assert_eq!(result.unwrap(), 0, "claimable must be 0 at start_time");
}

#[test]
fn simulate_before_cliff_after_start() {
    let t = setup();
    let c = client(&t);
    let id = create_stream_with_cliff(&t, &c);

    let query = START_TIME + 100; // 1_100 — past start, before cliff (1_200)
    let result = c.simulate_claimable(&id, &query);

    assert!(result.is_ok(), "simulate_claimable must not return Err between start and cliff");
    assert_eq!(result.unwrap(), 0, "claimable must be 0 before cliff_time");
}

#[test]
fn simulate_at_cliff_time() {
    let t = setup();
    let c = client(&t);
    let id = create_stream_with_cliff(&t, &c);

    let result = c.simulate_claimable(&id, &CLIFF_TIME);

    assert!(result.is_ok(), "simulate_claimable must not return Err at cliff_time");
    assert_eq!(result.unwrap(), 0, "claimable must be 0 at cliff_time exactly");
}

#[test]
fn simulate_just_past_cliff() {
    let t = setup();
    let c = client(&t);
    let id = create_stream_with_cliff(&t, &c);

    let result = c.simulate_claimable(&id, &(CLIFF_TIME + 1));

    assert!(result.is_ok(), "simulate_claimable must not return Err just past cliff");
    assert!(result.unwrap() > 0, "claimable must be positive one second past cliff_time");
}

#[test]
fn simulate_no_negative_before_start() {
    let t = setup();
    let c = client(&t);
    let id = create_stream_with_cliff(&t, &c);

    let result = c.simulate_claimable(&id, &0u64);

    assert!(result.is_ok(), "simulate_claimable must not return Err for query_time=0");
    assert!(result.unwrap() >= 0, "simulate_claimable must never return a negative value");
}
