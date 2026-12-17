#![cfg(test)]

use super::*;
use std::vec;
use soroban_sdk::{
    testutils::{Address as _, Events, Ledger, MockAuth, MockAuthInvoke},
    Address, BytesN, Env, IntoVal, String, TryFromVal,
};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn fake_salt(env: &Env, n: u8) -> BytesN<32> {
    BytesN::from_array(env, &[n; 32])
}

/// Upload a valid Soroban WASM fixture and return its hash.
/// Uses a minimal pre-built WASM that the Soroban host accepts.
fn upload_child_wasm(env: &Env) -> BytesN<32> {
    const CHILD_WASM: &[u8] = soroban_sdk::contractfile!(
        file = "test_fixtures/child_contract.wasm",
        sha256 = "fd41d2f77920ca07b723e05f732a82db4c2f6459eb2be6b40c4f225434569550"
    );
    env.deployer().upload_contract_wasm(CHILD_WASM)
}

fn has_event(env: &Env, name: &str) -> bool {
    let events = env.events().all();
    (0..events.len()).any(|index| {
        let (_, topics, _) = events.get(index).unwrap();
        topics.get(0).map(|topic| {
            let actual = Symbol::try_from_val(env, &topic).unwrap();
            actual == Symbol::new(env, name)
        }).unwrap_or(false)
    })
}

// ---------------------------------------------------------------------------
// Tests — init and auth only (no WASM required)
// ---------------------------------------------------------------------------

#[test]
fn test_initialize_stores_admin() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);

    c.initialize(&admin);
    assert_eq!(c.get_admin(), Some(admin));
}

#[test]
fn test_initialize_rejects_double_init() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);

    c.initialize(&admin);
    let result = c.try_initialize(&admin);
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, FactoryError::AlreadyInitialized),
        _ => panic!("expected AlreadyInitialized"),
    }
}

#[test]
fn test_get_deployed_contracts_empty_before_any_deployment() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    assert_eq!(c.get_deployed_contracts(&0, &20).len(), 0);
    assert_eq!(c.get_deployed_contract_count(), 0);
}

/// `get_admin` is the one factory getter that returns a plain `Option<Address>`
/// instead of a typed `Result<_, FactoryError>`. On a freshly-deployed factory
/// that has never been initialized, it must return `None` rather than panicking
/// or surfacing `FactoryError::NotInitialized` (which is what the
/// `Result`-returning entry points such as `deploy_stream_contract` and
/// `propose_admin` use for the same "not yet set up" condition). This mirrors
/// the treasury contract's `get_admin` behaviour.
#[test]
fn test_get_admin_returns_none_before_init() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);

    // No initialize() call: the admin key has never been written.
    assert_eq!(c.get_admin(), None);

    // Contrast: a Result-returning entry point reports NotInitialized instead.
    let result = c.try_propose_admin(&Address::generate(&env));
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, FactoryError::NotInitialized),
        _ => panic!("expected NotInitialized"),
    }
}

#[test]
fn test_propose_admin_same_as_current_is_rejected() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);

    c.initialize(&admin);

    // Proposing the current admin as the new admin is a no-op transfer.
    let result = c.try_propose_admin(&admin);
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, FactoryError::NewAdminSameAsCurrent),
        _ => panic!("expected NewAdminSameAsCurrent"),
    }
}

#[test]
fn test_propose_admin_then_accept_admin_transfers() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    let new_admin = Address::generate(&env);

    c.initialize(&admin);

    c.propose_admin(&new_admin);
    c.accept_admin(&new_admin);

    assert_eq!(c.get_admin(), Some(new_admin));
}

#[test]
fn test_deploy_not_initialized_rejected() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);

    // Call deploy before initialize — must fail with NotInitialized.
    let result = c.try_deploy_stream_contract(
        &admin,
        &BytesN::from_array(&env, &[0xAB_u8; 32]),
        &fake_salt(&env, 1),
        &None::<String>,
    );
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, FactoryError::NotInitialized),
        _ => panic!("expected NotInitialized"),
    }
}

#[test]
fn test_deploy_unauthorized_non_admin() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    let attacker = Address::generate(&env);

    c.initialize(&admin);

    // attacker ≠ stored admin → Unauthorized
    let result = c.try_deploy_stream_contract(
        &attacker,
        &BytesN::from_array(&env, &[0xAB_u8; 32]),
        &fake_salt(&env, 1),
        &None::<String>,
    );
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, FactoryError::Unauthorized),
        _ => panic!("expected Unauthorized"),
    }
}

#[test]
fn test_deploy_rejects_caller_matching_child_contract_address() {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_sequence_number(42);
    env.ledger().set_timestamp(1000);

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);

    // Deploy a child contract so we have a real child contract address.
    let child_addr = c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 1), &None);

    // Attempt to deploy again, but authenticate as the child contract's own
    // address. The child address is NOT the stored admin, so the call must be
    // rejected even though the caller's address matches a previously-deployed
    // child contract (the admin check is strictly identity-based).
    let result = c.try_deploy_stream_contract(
        &child_addr,
        &wasm_hash,
        &fake_salt(&env, 2),
        &None,
    );
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, FactoryError::Unauthorized),
        _ => panic!("expected Unauthorized"),
    }
}

#[test]
fn test_get_deployment_info_unknown_address_returns_none() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let random_addr = Address::generate(&env);
    assert!(c.get_deployment_info(&random_addr).is_none());
}

// ---------------------------------------------------------------------------
// Tests — deployment (require pre-built WASM)
// ---------------------------------------------------------------------------

#[test]
fn test_deploy_records_metadata_and_registry() {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_sequence_number(42);
    env.ledger().set_timestamp(1000);

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);
    let child_addr = c
        .deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 1), &None::<String>);
    assert!(has_event(&env, "StreamContractDeployed"));
    // Registry has one entry.
    let contracts = c.get_deployed_contracts(&0, &20);
    assert_eq!(contracts.len(), 1);
    assert_eq!(c.get_deployed_contract_count(), 1);
    assert_eq!(contracts.get(0).unwrap(), child_addr);
    // Metadata is correct.
    let info = c.get_deployment_info(&child_addr).unwrap();
    assert_eq!(info.deployer, admin);
    assert_eq!(info.deploy_ledger, 42);
    assert_eq!(info.deploy_timestamp, 1000);
    assert_eq!(info.wasm_hash, wasm_hash);
    assert_eq!(info.contract_address, child_addr);
    assert_eq!(info.label, None);
}

#[test]
fn test_deployment_deployer_metadata_survives_admin_transfer() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let original_admin = Address::generate(&env);
    let new_admin = Address::generate(&env);
    c.initialize(&original_admin);

    let wasm_hash = upload_child_wasm(&env);
    let first_child = c.deploy_stream_contract(&original_admin, &wasm_hash, &fake_salt(&env, 41), &None);

    c.propose_admin(&new_admin);
    c.accept_admin(&new_admin);

    let first_info = c.get_deployment_info(&first_child).unwrap();
    assert_eq!(first_info.deployer, original_admin);

    let second_child = c.deploy_stream_contract(&new_admin, &wasm_hash, &fake_salt(&env, 42), &None);
    let second_info = c.get_deployment_info(&second_child).unwrap();
    assert_eq!(second_info.deployer, new_admin);
}

#[test]
fn test_different_salts_give_different_addresses() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);

    let addr1 = c
        .deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 1), &None::<String>);
    let addr2 = c
        .deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 2), &None::<String>);

    // Different salts must produce different child addresses.
    assert_ne!(addr1, addr2);
}

#[test]
fn test_deploy_multiple_contracts_all_listed_in_order() {
    let env = Env::default();
    env.mock_all_auths();

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);

    let addr1 = c
        .deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 10), &None::<String>);
    let addr2 = c
        .deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 20), &None::<String>);
    let addr3 = c
        .deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 30), &None::<String>);

    let contracts = c.get_deployed_contracts(&0, &20);
    assert_eq!(contracts.len(), 3);
    assert_eq!(contracts.get(0).unwrap(), addr1);
    assert_eq!(contracts.get(1).unwrap(), addr2);
    assert_eq!(contracts.get(2).unwrap(), addr3);
    assert_eq!(c.get_deployed_contract_count(), 3);
}

#[test]
fn test_deploy_stores_label_and_info_roundtrips() {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_sequence_number(7);
    env.ledger().set_timestamp(12345);

    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);
    let label = String::from_str(&env, "production-mainnet-v2");
    let child_addr = c
        .deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 5), &Some(label.clone()));

    let info = c.get_deployment_info(&child_addr).unwrap();
    assert_eq!(info.label, Some(label));
    assert_eq!(info.contract_address, child_addr);
    assert_eq!(info.status, DeploymentStatus::Active);
}

#[test]
fn test_deprecate_deployment_updates_info_and_active_listing() {
    let env = Env::default();
    env.mock_all_auths();
    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);
    let wasm_hash = upload_child_wasm(&env);
    let first = c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 61), &None);
    let second = c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 62), &None);

    assert_eq!(c.get_active_deployed_contracts(&0, &20).len(), 2);
    c.deprecate_deployment(&admin, &first);

    assert_eq!(c.get_deployment_info(&first).unwrap().status, DeploymentStatus::Deprecated);
    assert_eq!(c.get_deployed_contracts(&0, &20).len(), 2);
    let active = c.get_active_deployed_contracts(&0, &20);
    assert_eq!(active.len(), 1);
    assert_eq!(active.get(0).unwrap(), second);
}

// ---------------------------------------------------------------------------
// Tests — Issue #1: limit == 0 should return empty page
// ---------------------------------------------------------------------------

#[test]
fn test_get_deployed_contracts_with_zero_limit_returns_empty_page() {
    let env = Env::default();
    env.mock_all_auths();
    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);
    // Deploy some contracts.
    c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 1), &None);
    c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 2), &None);
    c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 3), &None);

    // Requesting limit=0 should still return empty page, not all contracts.
    // The limit is capped at min(0, MAX_DEPLOYMENT_PAGE_SIZE) = 0, producing empty range.
    let page = c.get_deployed_contracts(&0, &0);
    assert_eq!(page.len(), 0);
}

// ---------------------------------------------------------------------------
// Tests — Issue #2: start > count should return empty page without panicking
// ---------------------------------------------------------------------------

#[test]
fn test_get_deployed_contracts_with_start_beyond_count_returns_empty() {
    let env = Env::default();
    env.mock_all_auths();
    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);
    // Deploy 3 contracts (indices 0, 1, 2).
    c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 1), &None);
    c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 2), &None);
    c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 3), &None);

    // Requesting start=10 (beyond count=3) must not panic.
    // The range is computed as: end = start.saturating_add(limit).min(count)
    // end = 10.saturating_add(20).min(3) = 30.min(3) = 3
    // Loop range is 10..3 which is empty, so an empty Vec is returned.
    let page = c.get_deployed_contracts(&10, &20);
    assert_eq!(page.len(), 0);
}

#[test]
fn test_get_deployed_contracts_with_start_beyond_count_no_panic_various_limits() {
    let env = Env::default();
    env.mock_all_auths();
    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);
    // Deploy 5 contracts.
    for i in 1..=5 {
        c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, i as u8), &None);
    }

    // Test several start values beyond count.
    let test_cases = vec![
        (100, 10),  // start >> count, limit normal
        (5, 1),     // start == count, limit=1
        (6, 100),   // start > count, limit large
        (1000, 0),  // start >> count, limit=0
    ];

    for (start, limit) in test_cases {
        let page = c.get_deployed_contracts(&start, &limit);
        assert_eq!(page.len(), 0);
    }
}

// ---------------------------------------------------------------------------
// Tests — Issue #3: undeprecate_deployment should allow reverting deprecation
// ---------------------------------------------------------------------------

#[test]
fn test_undeprecate_deployment_reverts_deprecated_to_active() {
    let env = Env::default();
    env.mock_all_auths();
    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);
    let contract = c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 1), &None);

    // Verify contract is active initially.
    assert_eq!(c.get_deployment_info(&contract).unwrap().status, DeploymentStatus::Active);

    // Deprecate the contract.
    c.deprecate_deployment(&admin, &contract);
    assert_eq!(c.get_deployment_info(&contract).unwrap().status, DeploymentStatus::Deprecated);

    // Verify it's excluded from active listings.
    assert_eq!(c.get_active_deployed_contracts(&0, &20).len(), 0);

    // Undeprecate the contract.
    c.undeprecate_deployment(&admin, &contract);
    assert_eq!(c.get_deployment_info(&contract).unwrap().status, DeploymentStatus::Active);

    // Verify it's restored to active listings.
    let active = c.get_active_deployed_contracts(&0, &20);
    assert_eq!(active.len(), 1);
    assert_eq!(active.get(0).unwrap(), contract);
}

#[test]
fn test_undeprecate_deployment_on_unknown_contract_fails() {
    let env = Env::default();
    env.mock_all_auths();
    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let unknown = Address::generate(&env);
    let result = c.try_undeprecate_deployment(&admin, &unknown);
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, FactoryError::UnknownDeployment),
        _ => panic!("expected UnknownDeployment"),
    }
}

#[test]
fn test_undeprecate_deployment_non_admin_rejected() {
    let env = Env::default();
    env.mock_all_auths();
    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    let non_admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);
    let contract = c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 1), &None);
    c.deprecate_deployment(&admin, &contract);

    let result = c.try_undeprecate_deployment(&non_admin, &contract);
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, FactoryError::Unauthorized),
        _ => panic!("expected Unauthorized"),
    }
}

// ---------------------------------------------------------------------------
// Tests — Issue #4: get_active_deployed_contracts fallback for missing info
// ---------------------------------------------------------------------------

#[test]
fn test_get_active_deployed_contracts_missing_info_treated_as_active() {
    let env = Env::default();
    env.mock_all_auths();
    let factory_id = env.register(StreamFactory, ());
    let c = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    c.initialize(&admin);

    let wasm_hash = upload_child_wasm(&env);
    // Deploy two contracts normally.
    let first = c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 1), &None);
    let second = c.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 2), &None);

    // Manually remove the info for the second contract to simulate a contract_index_key
    // entry with no matching DeploymentInfo (edge case that might occur from storage
    // inconsistency or legacy migrations).
    env.storage()
        .persistent()
        .remove(&info_key(&env, &second));

    // get_active_deployed_contracts should treat the second contract as active
    // (via the .unwrap_or(true) fallback) even though its info is missing.
    let active = c.get_active_deployed_contracts(&0, &20);
    assert_eq!(active.len(), 2);
    assert_eq!(active.get(0).unwrap(), first);
    assert_eq!(active.get(1).unwrap(), second);

    // Verify the info is indeed missing.
    assert!(c.get_deployment_info(&second).is_none());
}

// ---------------------------------------------------------------------------
// Issue #1075: factory-deployed contract governed via governance execute()
//
// Actual behaviour documented by this test: the factory can deploy a child
// contract and governance can queue/execute a proposal whose target is that
// child, but the child WASM fixture exposes no entry points, so an
// admin-function call on the child itself cannot land — execute() surfaces
// InvokeFailed and the proposal is marked Failed (retryable). Governance
// forwarding itself works: a second proposal targeting the factory's
// admin-only deprecate_deployment(child) executes successfully and flips the
// deployed child's registry status to Deprecated.
// ---------------------------------------------------------------------------

#[test]
fn test_factory_deployed_child_governed_via_governance_execute() {
    use sorostream_governance::{
        GovernanceContract, GovernanceContractClient, GovernanceError, ProposalStatus,
    };

    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_000);

    // Factory deploys the child stream contract.
    let factory_id = env.register(StreamFactory, ());
    let factory = StreamFactoryClient::new(&env, &factory_id);
    let admin = Address::generate(&env);
    factory.initialize(&admin);
    let wasm_hash = upload_child_wasm(&env);
    let child = factory.deploy_stream_contract(&admin, &wasm_hash, &fake_salt(&env, 7), &None);
    assert_eq!(
        factory.get_deployment_info(&child).unwrap().status,
        DeploymentStatus::Active
    );

    // Governance with a 1-second voting period and 1-second timelock.
    let gov_id = env.register(GovernanceContract, ());
    let gov = GovernanceContractClient::new(&env, &gov_id);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env.register_stellar_asset_contract_v2(token_admin).address();
    gov.initialize(&admin, &guardian, &token, &0u64, &0u64, &1u64, &1u64);
    soroban_sdk::token::StellarAssetClient::new(&env, &token).mint(&admin, &1);

    // Proposal 1: call an admin function on the factory-deployed child.
    // The child fixture has no such entry point, so execution must fail
    // honestly rather than silently succeed.
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> =
        soroban_sdk::Vec::from_array(&env, [admin.clone().into_val(&env)]);
    let prop_id = gov.create_proposal(
        &admin,
        &child,
        &Symbol::new(&env, "initialize"),
        &calldata,
    );
    gov.vote(&admin, &prop_id, &true);
    let proposal = gov.get_proposal(&prop_id);
    env.ledger().set_timestamp(proposal.vote_end + 1);
    gov.queue(&prop_id);
    let queued = gov.get_proposal(&prop_id);
    assert_eq!(queued.status, ProposalStatus::Queued);
    env.ledger().set_timestamp(queued.eta);
    assert_eq!(
        gov.try_execute(&prop_id),
        Err(Ok(GovernanceError::InvokeFailed))
    );
    assert_eq!(gov.get_proposal(&prop_id).status, ProposalStatus::Failed);

    // Proposal 2: governance forwards the factory's admin-only
    // deprecate_deployment(child) call; this one lands and the deployed
    // child's registry status flips to Deprecated.
    soroban_sdk::token::StellarAssetClient::new(&env, &token).mint(&admin, &1);
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::from_array(
        &env,
        [admin.clone().into_val(&env), child.clone().into_val(&env)],
    );
    let prop2 = gov.create_proposal(
        &admin,
        &factory_id,
        &Symbol::new(&env, "deprecate_deployment"),
        &calldata,
    );
    gov.vote(&admin, &prop2, &true);
    let proposal = gov.get_proposal(&prop2);
    env.ledger().set_timestamp(proposal.vote_end + 1);
    gov.queue(&prop2);
    let queued = gov.get_proposal(&prop2);
    env.ledger().set_timestamp(queued.eta);
    gov.execute(&prop2);
    assert_eq!(gov.get_proposal(&prop2).status, ProposalStatus::Executed);
    assert_eq!(
        factory.get_deployment_info(&child).unwrap().status,
        DeploymentStatus::Deprecated
    );
}
