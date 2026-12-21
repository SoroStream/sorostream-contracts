use super::*;
use soroban_sdk::{testutils::Address as _, vec, xdr::ToXdr, Address, Env, Map};

fn setup() -> (Env, Address, Address, Address) {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MultiSigContract, ());
    let owners = [Address::generate(&env), Address::generate(&env)];
    let client = MultiSigContractClient::new(&env, &contract_id);
    client.initialize(&vec![&env, owners[0].clone(), owners[1].clone()], &2);
    (env, contract_id, owners[0].clone(), owners[1].clone())
}

#[test]
fn owner_management_methods_preserve_their_invariants() {
    let (env, contract_id, owner, _) = setup();
    let client = MultiSigContractClient::new(&env, &contract_id);

    assert_eq!(
        client.try_remove_owner(&owner),
        Err(Ok(MultiSigError::ThresholdExceedsOwners)),
        "removing an owner must not make the threshold unreachable"
    );
    assert_eq!(
        client.try_change_threshold(&0),
        Err(Ok(MultiSigError::InvalidThreshold)),
        "the threshold must remain between one and owner_count"
    );
    assert_eq!(
        client.try_add_owner(&owner),
        Err(Ok(MultiSigError::OwnerAlreadyExists)),
        "an existing owner cannot be added twice"
    );
}

#[test]
fn add_owner_rejects_a_duplicate_of_an_address_added_at_runtime() {
    // Issue #1047: extends owner_management_methods_preserve_their_invariants
    // to the harder case — the duplicate rejection must also apply to
    // addresses that joined the owner set via a successful add_owner call,
    // not just to the initial owners from initialize(). Otherwise a bug in
    // the post-add bookkeeping could let the owner set grow past its true
    // size and silently violate the threshold invariant.
    let (env, contract_id, _, _) = setup();
    let client = MultiSigContractClient::new(&env, &contract_id);

    let new_owner = Address::generate(&env);
    assert!(
        !client.is_owner(&new_owner),
        "test precondition: the candidate must start outside the owner set"
    );

    // First add succeeds, so the candidate is now an owner.
    client.add_owner(&new_owner);
    assert!(client.is_owner(&new_owner));
    let owners_after_first_add = client.get_owners();
    let owner_count_after_first_add = client.owner_count();

    // Re-adding the same address must be rejected with OwnerAlreadyExists.
    assert_eq!(
        client.try_add_owner(&new_owner),
        Err(Ok(MultiSigError::OwnerAlreadyExists)),
        "an address that just became an owner cannot be added again"
    );

    // Set and count are unchanged by the failed call: the rejection path
    // must not mutate any owner-tracking state.
    assert_eq!(client.get_owners(), owners_after_first_add);
    assert_eq!(client.owner_count(), owner_count_after_first_add);
}

#[test]
fn single_owner_threshold_cannot_exceed_one() {
    let env = Env::default();
    let contract_id = env.register(MultiSigContract, ());
    let client = MultiSigContractClient::new(&env, &contract_id);
    let owner = Address::generate(&env);

    assert_eq!(
        client.try_initialize(&vec![&env, owner], &2),
        Err(Ok(MultiSigError::InvalidThreshold))
    );
}

#[test]
fn self_targeting_intent_records_the_method_whose_invariants_apply() {
    let (env, contract_id, owner, _) = setup();
    let client = MultiSigContractClient::new(&env, &contract_id);
    let id = client.propose(
        &owner,
        &contract_id,
        &Symbol::new(&env, "remove_owner"),
        &Bytes::new(&env),
        &u64::MAX,
    );

    let intent = client.get_intent(&id);
    assert_eq!(intent.target, contract_id);
    assert_eq!(intent.function, Symbol::new(&env, "remove_owner"));
}

#[test]
fn propose_accepts_arbitrary_target_function_and_calldata_verbatim() {
    let (env, contract_id, owner, _) = setup();
    let client = MultiSigContractClient::new(&env, &contract_id);
    // `propose` performs no validation of the intent's target, function or
    // calldata: reviewers must decode the calldata themselves before
    // approving, since nothing here constrains what is being proposed.
    let arbitrary_target = Address::generate(&env);
    let arbitrary_function = Symbol::new(&env, "some_unrelated_function");
    let arbitrary_calldata = Bytes::from_array(&env, &[0xde, 0xad, 0xbe, 0xef]);

    let id = client.propose(
        &owner,
        &arbitrary_target,
        &arbitrary_function,
        &arbitrary_calldata,
        &u64::MAX,
    );

    let intent = client.get_intent(&id);
    assert_eq!(intent.target, arbitrary_target);
    assert_eq!(intent.function, arbitrary_function);
    assert_eq!(intent.calldata, arbitrary_calldata);
    assert_eq!(intent.approval_count, 0);
}

#[test]
fn typed_self_targeting_call_cannot_bypass_checks_while_bytes_dispatch_is_broken() {
    let (env, contract_id, owner, second_owner) = setup();
    let client = MultiSigContractClient::new(&env, &contract_id);
    let id = client.propose(
        &owner,
        &contract_id,
        &Symbol::new(&env, "remove_owner"),
        &Bytes::new(&env),
        &u64::MAX,
    );

    assert!(!client.approve(&owner, &id));
    // `approve` supplies the calldata Bytes as one argument. `remove_owner`
    // expects an Address, so dispatch fails before its invariant code runs.
    assert!(client.try_approve(&second_owner, &id).is_err());
    assert_eq!(client.owner_count(), 2);
    assert_eq!(client.get_intent(&id).approval_count, 1);
}

/// `propose` stores calldata verbatim with no decode validation (see the
/// module doc comment) — decoding, and rejecting `InvalidCalldata`, happens
/// at `approve` time instead, once the approval threshold is reached and the
/// args are actually needed for dispatch.
#[test]
fn approve_rejects_calldata_that_decodes_as_non_vec_val() {
    let (env, contract_id, owner, second_owner) = setup();
    let client = MultiSigContractClient::new(&env, &contract_id);
    let target = Address::generate(&env);
    let function = Symbol::new(&env, "transfer");

    let reaches_threshold_with_invalid_calldata = |calldata: &Bytes| {
        let id = client.propose(&owner, &target, &function, calldata, &u64::MAX);
        // First approval: below the threshold (2), so it's recorded but not
        // yet dispatched/decoded.
        assert!(!client.approve(&owner, &id));
        // Second approval reaches the threshold and triggers the decode.
        assert_eq!(
            client.try_approve(&second_owner, &id),
            Err(Ok(MultiSigError::InvalidCalldata)),
        );
    };

    // Valid XDR for a bare `Val` (not a `Vec<Val>`): decoding as `Vec<Val>`
    // must fail rather than silently reinterpret the bytes.
    let bare_val = Val::from(1u32).to_xdr(&env);
    reaches_threshold_with_invalid_calldata(&bare_val);

    // Valid XDR for a `Map<Val, Val>`: a different container type that must
    // likewise be rejected.
    let mut map = Map::<Val, Val>::new(&env);
    map.set(Val::from(1u32), Val::from(2u32));
    let map_xdr = map.to_xdr(&env);
    reaches_threshold_with_invalid_calldata(&map_xdr);

    // The empty-calldata shortcut must remain unaffected, both at propose
    // and approve time.
    let id = client.propose(&owner, &target, &function, &Bytes::new(&env), &u64::MAX);
    assert!(!client.approve(&owner, &id));
    assert!(
        client.try_approve(&second_owner, &id).is_ok(),
        "empty calldata must still be accepted"
    );
}


// ── #939: swap-and-pop keeps the owner slots consistent across removals ─────

/// True when `owners` holds exactly `expected`, each once, in any order.
fn same_owner_set(owners: &Vec<Address>, expected: &[&Address]) -> bool {
    if owners.len() as usize != expected.len() {
        return false;
    }
    expected.iter().all(|addr| owners.iter().filter(|o| o == *addr).count() == 1)
}

#[test]
fn sequential_removals_keep_owner_slots_consistent() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MultiSigContract, ());
    let client = MultiSigContractClient::new(&env, &contract_id);

    let a = Address::generate(&env);
    let b = Address::generate(&env);
    let c = Address::generate(&env);
    let d = Address::generate(&env);
    let e = Address::generate(&env);
    client.initialize(&vec![&env, a.clone(), b.clone(), c.clone(), d.clone(), e.clone()], &2);

    // Remove a non-last owner (slot 1: `e` is swapped into it), then another
    // non-last owner (slot 0: the new last owner, `d`, is swapped into it).
    client.remove_owner(&b);
    assert_eq!(client.get_owners(), vec![&env, a.clone(), e.clone(), c.clone(), d.clone()]);
    client.remove_owner(&a);

    let owners = client.get_owners();
    assert_eq!(owners, vec![&env, d.clone(), e.clone(), c.clone()]);
    assert_eq!(client.owner_count(), 3);

    // Exactly the remaining set: no stale entries, no duplicates.
    assert!(same_owner_set(&owners, &[&c, &d, &e]));
    assert!(!client.is_owner(&a));
    assert!(!client.is_owner(&b));

    // A third removal (of the last slot) and a re-add still keep slots dense.
    client.remove_owner(&c);
    client.add_owner(&a);
    assert_eq!(client.get_owners(), vec![&env, d.clone(), e.clone(), a.clone()]);
    assert_eq!(client.owner_count(), 3);
}

// ── #1046: swap-and-pop compaction in remove_owner_storage ─────────────────

#[test]
fn removing_non_last_owner_compacts_slots_without_changing_behavior() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MultiSigContract, ());
    let client = MultiSigContractClient::new(&env, &contract_id);

    let a = Address::generate(&env);
    let b = Address::generate(&env);
    let c = Address::generate(&env);
    let d = Address::generate(&env);
    client.initialize(&vec![&env, a.clone(), b.clone(), c.clone(), d.clone()], &2);

    // Remove a non-last owner (slot 1). The last owner (`d`) is read from
    // its slot and swapped into the vacated slot.
    client.remove_owner(&b);

    assert_eq!(client.get_owners(), vec![&env, a.clone(), d.clone(), c.clone()]);
    assert_eq!(client.owner_count(), 3);
    assert!(!client.is_owner(&b));
    assert!(client.is_owner(&a));
    assert!(client.is_owner(&c));
    assert!(client.is_owner(&d));

    // The moved owner is still a fully functional owner: it can be removed
    // and the remaining slots stay dense.
    client.remove_owner(&d);
    assert_eq!(client.get_owners(), vec![&env, a.clone(), c.clone()]);
    assert_eq!(client.owner_count(), 2);
    assert!(!client.is_owner(&d));
}

// ── #940: a self-targeting `add_owner` intent through propose() + approve() ─

#[test]
fn self_targeting_add_owner_intent_runs_through_propose_and_approve() {
    use soroban_sdk::IntoVal;

    let (env, contract_id, owner1, owner2) = setup();
    let client = MultiSigContractClient::new(&env, &contract_id);
    let new_owner = Address::generate(&env);

    // add_owner(new_owner) encoded as the XDR of its argument list.
    let args: Vec<Val> = vec![&env, new_owner.into_val(&env)];
    let calldata = args.to_xdr(&env);

    let id = client.propose(
        &owner1,
        &contract_id,
        &Symbol::new(&env, "add_owner"),
        &calldata,
        &(env.ledger().timestamp() + 1_000),
    );

    assert!(!client.approve(&owner1, &id));
    assert!(!client.is_owner(&new_owner));
    assert!(client.approve(&owner2, &id), "the second approval reaches the 2-of-2 threshold");

    assert!(client.is_owner(&new_owner), "the self-targeting intent must add the owner");
    assert_eq!(client.owner_count(), 3);
    assert_eq!(client.get_intent(&id).status, IntentStatus::Executed);
}

// ── #1089: a self-targeting intent for a non-admin function ────────────────

/// Complement to #940 (the three self-gated admin methods): an intent that
/// targets the multisig itself but names some other function — a read-only
/// method (`get_threshold`) or a method that does not exist at all — is
/// accepted and stored by `propose`, because `propose` imposes no
/// restriction on target/function/calldata. The rejection happens only at
/// execution time: once the threshold is reached, self-dispatch has no
/// handler for the function, so `approve` returns `InvalidCalldata` and
/// the approval is reverted (the intent stays `Pending` with only the
/// earlier approvals recorded). This pins that behaviour as intentional.
#[test]
fn self_targeting_non_admin_intent_is_stored_but_rejected_at_execution() {
    for function in ["get_threshold", "no_such_method"] {
        let (env, contract_id, owner, second_owner) = setup();
        let client = MultiSigContractClient::new(&env, &contract_id);

        // propose() stores the intent verbatim; it does not reject a
        // self-targeting function outside the admin set.
        let id = client.propose(
            &owner,
            &contract_id,
            &Symbol::new(&env, function),
            &Bytes::new(&env),
            &u64::MAX,
        );
        let intent = client.get_intent(&id);
        assert_eq!(intent.target, contract_id);
        assert_eq!(intent.function, Symbol::new(&env, function));
        assert_eq!(intent.status, IntentStatus::Pending);
        assert_eq!(intent.approval_count, 0);

        // The first approval is below the 2-of-2 threshold, so nothing is
        // dispatched yet.
        assert!(!client.approve(&owner, &id));

        // The second approval reaches the threshold and triggers
        // self-dispatch, which has no handler for this function: approve
        // fails with InvalidCalldata rather than executing anything.
        assert_eq!(
            client.try_approve(&second_owner, &id),
            Err(Ok(MultiSigError::InvalidCalldata)),
            "self-targeting {function} must be rejected at execution time"
        );

        // The failed approval is reverted: the intent is still Pending with
        // only the first approval recorded, and no state changed.
        let intent = client.get_intent(&id);
        assert_eq!(intent.status, IntentStatus::Pending);
        assert_eq!(intent.approval_count, 1);
        assert_eq!(client.owner_count(), 2);
        assert_eq!(client.get_threshold(), 2);
    }
}
