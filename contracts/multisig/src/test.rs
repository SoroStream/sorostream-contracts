#![cfg(test)]

use super::*;
use soroban_sdk::{
    testutils::Address as _,
    Address, Env, Vec,
};

fn env_with_auth() -> Env {
    let env = Env::default();
    env.mock_all_auths();
    env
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
    let by_proposer = c.get_intents_by_proposer(&proposer);
    assert_eq!(by_proposer.len(), 2);
    assert!(by_proposer.contains(&id1));
    assert!(by_proposer.contains(&id2));

    let by_other = c.get_intents_by_proposer(&other);
    assert_eq!(by_other.len(), 1);
    assert!(by_other.contains(&id3));

    // Target index.
    let by_target_a = c.get_intents_by_target(&target_a);
    assert_eq!(by_target_a.len(), 2);
    assert!(by_target_a.contains(&id1));
    assert!(by_target_a.contains(&id3));

    let by_target_b = c.get_intents_by_target(&target_b);
    assert_eq!(by_target_b.len(), 1);
    assert!(by_target_b.contains(&id2));

    // Unknown address yields an empty list.
    let unknown = Address::generate(&env);
    assert_eq!(c.get_intents_by_proposer(&unknown).len(), 0);
    assert_eq!(c.get_intents_by_target(&unknown).len(), 0);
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
