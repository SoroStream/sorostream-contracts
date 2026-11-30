#![cfg(test)]

use super::*;
use soroban_sdk::{
    contract, contractimpl,
    testutils::{Address as _, Events},
    Address, Env, TryFromVal,
};

/// Counts events emitted by `contract` whose first topic is `name`.
fn count_events(env: &Env, contract: &Address, name: &str) -> u32 {
    let wanted = Symbol::new(env, name);
    let mut n = 0;
    for (addr, topics, _) in env.events().all().iter() {
        if &addr != contract {
            continue;
        }
        if let Some(first) = topics.get(0) {
            if let Ok(sym) = Symbol::try_from_val(env, &first) {
                if sym == wanted {
                    n += 1;
                }
            }
        }
    }
    n
}

fn env_with_auth() -> Env {
    let env = Env::default();
    env.mock_all_auths();
    env
}

/// Target contract used to exercise the success/failure paths of `approve()`
/// and `retry()`. The `should_fail` flag is stored in instance storage so a
/// test can flip it between invocations.
#[contract]
pub struct MockFailableTarget;

#[contractimpl]
impl MockFailableTarget {
    pub fn set_should_fail(env: Env, should_fail: bool) {
        env.storage().instance().set(&"fail", &should_fail);
    }

    pub fn run(env: Env) -> u32 {
        let should_fail: bool = env
            .storage()
            .instance()
            .get(&"fail")
            .unwrap_or(false);
        if should_fail {
            panic!("mock target failure");
        }
        42u32
    }
}

#[test]
fn test_get_owners_returns_empty_before_initialize() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    assert_eq!(c.owner_count(), 0);
    assert_eq!(c.get_owners().len(), 0);
}

#[test]
fn test_get_owners_returns_all_owners() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let owner1 = Address::generate(&env);
    let owner2 = Address::generate(&env);
    let owner3 = Address::generate(&env);
    let owners = Vec::from_array(&env, [owner1.clone(), owner2.clone(), owner3.clone()]);

    c.initialize(&owners, &2u32);

    assert_eq!(c.owner_count(), 3);
    assert_eq!(c.get_owners(), owners);
}

#[test]
fn test_get_owners_reflects_removal() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let owner1 = Address::generate(&env);
    let owner2 = Address::generate(&env);
    let owner3 = Address::generate(&env);
    let owners = Vec::from_array(&env, [owner1.clone(), owner2.clone(), owner3.clone()]);

    c.initialize(&owners, &1u32);

    // Remove owner2 via the multi-sig itself (current contract auth).
    c.remove_owner(&owner2);

    let remaining = c.get_owners();
    assert_eq!(remaining.len(), 2);
    assert_eq!(remaining.get(0).unwrap(), owner1);
    assert_eq!(remaining.get(1).unwrap(), owner3);
}

#[test]
fn test_get_owners_after_multiple_add_remove_cycles() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    // Start with five owners. Threshold of 1 so removals are always allowed.
    let mut expected: Vec<Address> = Vec::new(&env);
    for _ in 0..5 {
        expected.push_back(Address::generate(&env));
    }
    c.initialize(&expected, &1u32);
    assert_eq!(c.owner_count(), 5);

    // Perform several cycles: remove an owner from the middle of the current
    // list (exercising swap-and-pop compaction), then add a fresh owner.
    for _ in 0..4 {
        let current = c.get_owners();
        assert!(current.len() >= 3);

        // Pick an owner from the middle of the current list.
        let victim = current.get(current.len() / 2).unwrap();
        c.remove_owner(&victim);

        // Update the expected set: drop the victim.
        let mut new_expected: Vec<Address> = Vec::new(&env);
        for i in 0..expected.len() {
            let addr = expected.get(i).unwrap();
            if addr != victim {
                new_expected.push_back(addr);
            }
        }
        expected = new_expected;

        // Add a fresh owner.
        let fresh = Address::generate(&env);
        c.add_owner(&fresh);
        expected.push_back(fresh);

        // (a) Length matches owner_count().
        let owners = c.get_owners();
        assert_eq!(owners.len(), c.owner_count());
        assert_eq!(owners.len(), expected.len());

        // (b) The returned set exactly matches the expected set.
        for i in 0..expected.len() {
            let addr = expected.get(i).unwrap();
            assert!(owners.contains(&addr));
        }
        for i in 0..owners.len() {
            let addr = owners.get(i).unwrap();
            assert!(expected.contains(&addr));
        }

        // (c) No duplicates in the returned Vec.
        for i in 0..owners.len() {
            let addr = owners.get(i).unwrap();
            for j in (i + 1)..owners.len() {
                assert_ne!(addr, owners.get(j).unwrap());
            }
        }
    }
}

#[test]
fn test_get_intents_by_proposer_and_target() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let proposer = Address::generate(&env);
    let other = Address::generate(&env);
    let target_a = Address::generate(&env);
    let target_b = Address::generate(&env);
    let owners = Vec::from_array(&env, [proposer.clone(), other.clone()]);

    c.initialize(&owners, &1u32);

    let calldata = soroban_sdk::Bytes::new(&env);
    let id1 = c.propose(&proposer, &target_a, &soroban_sdk::symbol_short!("fn_a"), &calldata, &1000u64);
    let id2 = c.propose(&proposer, &target_b, &soroban_sdk::symbol_short!("fn_b"), &calldata, &1000u64);
    let id3 = c.propose(&other, &target_a, &soroban_sdk::symbol_short!("fn_a"), &calldata, &1000u64);

    // Proposer index.
    let by_proposer = c.get_intents_by_proposer(&proposer, &0u32, &10u32);
    assert_eq!(by_proposer.len(), 2);
    assert!(by_proposer.contains(&id1));
    assert!(by_proposer.contains(&id2));

    let by_other = c.get_intents_by_proposer(&other, &0u32, &10u32);
    assert_eq!(by_other.len(), 1);
    assert!(by_other.contains(&id3));

    // Target index.
    let by_target_a = c.get_intents_by_target(&target_a, &0u32, &10u32);
    assert_eq!(by_target_a.len(), 2);
    assert!(by_target_a.contains(&id1));
    assert!(by_target_a.contains(&id3));

    let by_target_b = c.get_intents_by_target(&target_b, &0u32, &10u32);
    assert_eq!(by_target_b.len(), 1);
    assert!(by_target_b.contains(&id2));

    // Unknown address yields an empty list.
    let unknown = Address::generate(&env);
    assert_eq!(c.get_intents_by_proposer(&unknown, &0u32, &10u32).len(), 0);
    assert_eq!(c.get_intents_by_target(&unknown, &0u32, &10u32).len(), 0);
}

#[test]
fn test_get_intents_by_proposer_pagination() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let proposer = Address::generate(&env);
    let target = Address::generate(&env);
    let owners = Vec::from_array(&env, [proposer.clone()]);

    c.initialize(&owners, &1u32);

    let calldata = soroban_sdk::Bytes::new(&env);
    let mut ids = Vec::new(&env);
    for _ in 0..5 {
        ids.push_back(c.propose(
            &proposer,
            &target,
            &soroban_sdk::symbol_short!("fn"),
            &calldata,
            &1000u64,
        ));
    }

    // Full page.
    let all = c.get_intents_by_proposer(&proposer, &0u32, &10u32);
    assert_eq!(all.len(), 5);
    for i in 0..5u32 {
        assert_eq!(all.get(i).unwrap(), ids.get(i).unwrap());
    }

    // Offset slice.
    let page = c.get_intents_by_proposer(&proposer, &1u32, &2u32);
    assert_eq!(page.len(), 2);
    assert_eq!(page.get(0).unwrap(), ids.get(1).unwrap());
    assert_eq!(page.get(1).unwrap(), ids.get(2).unwrap());

    // Tail slice.
    let tail = c.get_intents_by_proposer(&proposer, &3u32, &10u32);
    assert_eq!(tail.len(), 2);
    assert_eq!(tail.get(0).unwrap(), ids.get(3).unwrap());
    assert_eq!(tail.get(1).unwrap(), ids.get(4).unwrap());
}

#[test]
fn test_get_intents_by_target_pagination() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let proposer = Address::generate(&env);
    let target = Address::generate(&env);
    let owners = Vec::from_array(&env, [proposer.clone()]);

    c.initialize(&owners, &1u32);

    let calldata = soroban_sdk::Bytes::new(&env);
    let mut ids = Vec::new(&env);
    for _ in 0..4 {
        ids.push_back(c.propose(
            &proposer,
            &target,
            &soroban_sdk::symbol_short!("fn"),
            &calldata,
            &1000u64,
        ));
    }

    let page = c.get_intents_by_target(&target, &1u32, &2u32);
    assert_eq!(page.len(), 2);
    assert_eq!(page.get(0).unwrap(), ids.get(1).unwrap());
    assert_eq!(page.get(1).unwrap(), ids.get(2).unwrap());
}

#[test]
fn test_get_intents_by_proposer_limit_clamped() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let proposer = Address::generate(&env);
    let target = Address::generate(&env);
    let owners = Vec::from_array(&env, [proposer.clone()]);

    c.initialize(&owners, &1u32);

    let calldata = soroban_sdk::Bytes::new(&env);
    let total = MAX_INTENT_PAGE_SIZE + 5;
    for _ in 0..total {
        c.propose(
            &proposer,
            &target,
            &soroban_sdk::symbol_short!("fn"),
            &calldata,
            &1000u64,
        );
    }

    // A limit larger than the cap is clamped to MAX_INTENT_PAGE_SIZE.
    let page = c.get_intents_by_proposer(&proposer, &0u32, &u32::MAX);
    assert_eq!(page.len(), MAX_INTENT_PAGE_SIZE);

    // The next page continues where the previous one left off.
    let next = c.get_intents_by_proposer(&proposer, &MAX_INTENT_PAGE_SIZE, &u32::MAX);
    assert_eq!(next.len(), 5);
}

#[test]
fn test_get_intents_by_target_limit_clamped() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let proposer = Address::generate(&env);
    let target = Address::generate(&env);
    let owners = Vec::from_array(&env, [proposer.clone()]);

    c.initialize(&owners, &1u32);

    let calldata = soroban_sdk::Bytes::new(&env);
    let total = MAX_INTENT_PAGE_SIZE + 3;
    for _ in 0..total {
        c.propose(
            &proposer,
            &target,
            &soroban_sdk::symbol_short!("fn"),
            &calldata,
            &1000u64,
        );
    }

    let page = c.get_intents_by_target(&target, &0u32, &u32::MAX);
    assert_eq!(page.len(), MAX_INTENT_PAGE_SIZE);

    let next = c.get_intents_by_target(&target, &MAX_INTENT_PAGE_SIZE, &u32::MAX);
    assert_eq!(next.len(), 3);
}

#[test]
fn test_get_intents_pagination_out_of_range_offset() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let proposer = Address::generate(&env);
    let target = Address::generate(&env);
    let owners = Vec::from_array(&env, [proposer.clone()]);

    c.initialize(&owners, &1u32);

    let calldata = soroban_sdk::Bytes::new(&env);
    c.propose(
        &proposer,
        &target,
        &soroban_sdk::symbol_short!("fn"),
        &calldata,
        &1000u64,
    );

    // Offset past the end returns an empty Vec.
    assert_eq!(c.get_intents_by_proposer(&proposer, &5u32, &10u32).len(), 0);
    assert_eq!(c.get_intents_by_target(&target, &5u32, &10u32).len(), 0);

    // Zero limit returns an empty Vec.
    assert_eq!(c.get_intents_by_proposer(&proposer, &0u32, &0u32).len(), 0);
    assert_eq!(c.get_intents_by_target(&target, &0u32, &0u32).len(), 0);
}

#[test]
fn test_get_intents_pagination_unknown_address() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let proposer = Address::generate(&env);
    let owners = Vec::from_array(&env, [proposer.clone()]);

    c.initialize(&owners, &1u32);

    let unknown = Address::generate(&env);
    assert_eq!(c.get_intents_by_proposer(&unknown, &0u32, &10u32).len(), 0);
    assert_eq!(c.get_intents_by_target(&unknown, &0u32, &10u32).len(), 0);
}

/// Verifies that `get_owners()` returns exactly the live owner set after
/// multiple `add_owner` / `remove_owner` (swap-and-pop compaction) cycles.
///
/// Scenario
/// --------
/// 1. Initialize with owner_a, owner_b, owner_c (slots 0, 1, 2).
/// 2. Remove owner_b (middle) → swap-and-pop moves owner_c into slot 1.
/// 3. Confirm: {owner_a, owner_c}, no duplicates, no stale entry.
/// 4. Add owner_d (slot 2).
/// 5. Remove owner_a (slot 0) → swap-and-pop moves owner_d into slot 0.
/// 6. Confirm: {owner_d, owner_c}, no duplicates, no stale entry.
/// 7. Add owner_e (slot 2), then remove owner_c (slot 1) → owner_e fills slot 1.
/// 8. Final confirmation: exactly {owner_d, owner_e}.
#[test]
fn test_get_owners_after_multiple_add_remove_compaction_cycles() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let owner_a = Address::generate(&env);
    let owner_b = Address::generate(&env);
    let owner_c = Address::generate(&env);
    let owner_d = Address::generate(&env);
    let owner_e = Address::generate(&env);

    // ── Step 1: initialize with three owners (threshold 1 so we can call
    //   remove_owner directly without routing through propose+approve) ────────
    let initial = Vec::from_array(&env, [owner_a.clone(), owner_b.clone(), owner_c.clone()]);
    c.initialize(&initial, &1u32);

    assert_eq!(c.owner_count(), 3);

    // ── Step 2: remove middle owner (owner_b, slot 1) ────────────────────────
    c.remove_owner(&owner_b);

    // ── Step 3: verify after first compaction ────────────────────────────────
    assert_eq!(c.owner_count(), 2);
    let owners = c.get_owners();
    assert_eq!(owners.len(), 2, "count mismatch after removing middle owner");
    assert!(!owners.contains(&owner_b), "removed owner_b still present");
    assert!(owners.contains(&owner_a), "owner_a missing");
    assert!(owners.contains(&owner_c), "owner_c missing");
    // No duplicates
    assert_eq!(
        owners.iter().filter(|o| *o == owner_a).count(), 1,
        "owner_a duplicated"
    );
    assert_eq!(
        owners.iter().filter(|o| *o == owner_c).count(), 1,
        "owner_c duplicated"
    );

    // ── Step 4: add owner_d ──────────────────────────────────────────────────
    c.add_owner(&owner_d);
    assert_eq!(c.owner_count(), 3);

    // ── Step 5: remove owner_a (now at slot 0) → owner_d swaps into slot 0 ──
    c.remove_owner(&owner_a);

    // ── Step 6: verify after second compaction ───────────────────────────────
    assert_eq!(c.owner_count(), 2);
    let owners = c.get_owners();
    assert_eq!(owners.len(), 2, "count mismatch after second removal");
    assert!(!owners.contains(&owner_a), "removed owner_a still present");
    assert!(owners.contains(&owner_c), "owner_c missing after second cycle");
    assert!(owners.contains(&owner_d), "owner_d missing after second cycle");
    for addr in &[&owner_c, &owner_d] {
        assert_eq!(
            owners.iter().filter(|o| o == *addr).count(), 1,
            "duplicate detected in second cycle"
        );
    }

    // ── Step 7: add owner_e then remove owner_c ──────────────────────────────
    c.add_owner(&owner_e);
    assert_eq!(c.owner_count(), 3);
    c.remove_owner(&owner_c);

    // ── Step 8: final confirmation ───────────────────────────────────────────
    assert_eq!(c.owner_count(), 2);
    let owners = c.get_owners();
    assert_eq!(owners.len(), 2, "count mismatch after third compaction");
    assert!(!owners.contains(&owner_a), "stale owner_a in final list");
    assert!(!owners.contains(&owner_b), "stale owner_b in final list");
    assert!(!owners.contains(&owner_c), "removed owner_c still in final list");
    assert!(owners.contains(&owner_d), "owner_d missing from final list");
    assert!(owners.contains(&owner_e), "owner_e missing from final list");
    assert_eq!(
        owners.iter().filter(|o| *o == owner_d).count(), 1,
        "owner_d duplicated in final list"
    );
    assert_eq!(
        owners.iter().filter(|o| *o == owner_e).count(), 1,
        "owner_e duplicated in final list"
    );
}

#[test]
fn test_get_intent_returns_stored_fields() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let proposer = Address::generate(&env);
    let target = Address::generate(&env);
    let owners = Vec::from_array(&env, [proposer.clone()]);

    c.initialize(&owners, &1u32);

    let intent_id = c.propose(
        &proposer,
        &target,
        &soroban_sdk::symbol_short!("fn"),
        &soroban_sdk::Bytes::new(&env),
        &1000u64,
    );

    let intent = c.get_intent(&intent_id);
    assert_eq!(intent.id, intent_id);
    assert_eq!(intent.proposer, proposer);
    assert_eq!(intent.target, target);
    assert_eq!(intent.status, super::IntentStatus::Pending);
    assert_eq!(intent.approval_count, 0);
}

#[test]
fn test_owner_count_never_underflows_when_removed_down_to_threshold() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let owner1 = Address::generate(&env);
    let owner2 = Address::generate(&env);
    let owner3 = Address::generate(&env);
    let owner4 = Address::generate(&env);
    let owners = Vec::from_array(
        &env,
        [owner1.clone(), owner2.clone(), owner3.clone(), owner4.clone()],
    );

    c.initialize(&owners, &2u32);
    assert_eq!(c.owner_count(), 4);
    assert_eq!(c.get_threshold(), 2);

    // Remove down to 3 owners, then down to exactly the configured threshold (2).
    c.remove_owner(&owner4);
    assert_eq!(c.owner_count(), 3);

    c.remove_owner(&owner3);
    assert_eq!(c.owner_count(), 2);

    // Attempting to remove below the configured threshold is rejected and owner_count remains 2.
    let res = c.try_remove_owner(&owner2);
    assert_eq!(res, Err(Ok(MultiSigError::ThresholdExceedsOwners)));
    assert_eq!(c.owner_count(), 2);
    assert_eq!(c.get_owners().len(), 2);
}

#[test]
fn test_set_admin_clears_stale_pending_admin() {
    // Issue #883: set_admin must clear any stale pending_admin set via propose_transfer_admin
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);

    let owner1 = Address::generate(&env);
    let owners = Vec::from_array(&env, [owner1.clone()]);
    c.initialize(&owners, &1u32);

    let pending_admin = Address::generate(&env);
    c.propose_transfer_admin(&pending_admin);

    // Verify pending_admin is currently set
    let pending: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&Symbol::new(&env, super::PENDING_ADMIN_KEY))
    });
    assert_eq!(pending, Some(pending_admin));

    // Calling set_admin overrides admin and clears pending_admin
    let new_admin = Address::generate(&env);
    c.set_admin(&new_admin);
    assert_eq!(c.get_admin(), Some(new_admin));

    // Pending admin is now cleared
    let pending_after: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&Symbol::new(&env, super::PENDING_ADMIN_KEY))
    });
    assert_eq!(pending_after, None);

    // Attempting to accept transfer fails because no pending admin exists
    let res = c.try_accept_transfer_admin();
    assert_eq!(res, Err(Ok(MultiSigError::NoPendingAdminTransfer)));
}

// ── External-call dispatch: `approve`/`retry` targeting another contract ───

#[test]
fn approve_executes_external_call_and_emits_completion() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);
    let target_id = env.register(MockFailableTarget, ());

    let owner = Address::generate(&env);
    c.initialize(&Vec::from_array(&env, [owner.clone()]), &1u32);

    let function = Symbol::new(&env, "run");
    let intent_id = c.propose(
        &owner,
        &target_id,
        &function,
        &soroban_sdk::Bytes::new(&env),
        &1000u64,
    );

    let executed = c.approve(&owner, &intent_id);
    assert!(executed);
    assert_eq!(count_events(&env, &id, "ExecutionCompleted"), 1);
    assert_eq!(c.get_intent(&intent_id).status, super::IntentStatus::Executed);
}

#[test]
fn approve_reports_failed_external_call_and_retry_can_then_succeed() {
    let env = env_with_auth();
    let id = env.register(MultiSigContract, ());
    let c = MultiSigContractClient::new(&env, &id);
    let target_id = env.register(MockFailableTarget, ());
    let target_client = MockFailableTargetClient::new(&env, &target_id);

    let owner = Address::generate(&env);
    c.initialize(&Vec::from_array(&env, [owner.clone()]), &1u32);

    target_client.set_should_fail(&true);

    let function = Symbol::new(&env, "run");
    let intent_id = c.propose(
        &owner,
        &target_id,
        &function,
        &soroban_sdk::Bytes::new(&env),
        &1000u64,
    );

    let executed = c.approve(&owner, &intent_id);
    assert!(executed);
    assert_eq!(count_events(&env, &id, "ExecutionFailed"), 1);
    assert_eq!(c.get_intent(&intent_id).status, super::IntentStatus::Failed);

    // Fix the target and retry: the same intent now executes successfully.
    target_client.set_should_fail(&false);
    let retried = c.retry(&owner, &intent_id);
    assert!(retried);
    assert_eq!(c.get_intent(&intent_id).status, super::IntentStatus::Executed);
}


