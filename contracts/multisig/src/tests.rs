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


// ── #1090: expiry is re-checked on the threshold-crossing approve() ────────

/// An intent that collects approvals up to one below the threshold and then
/// expires must not execute when the final approval arrives late: `approve`
/// checks `now > intent.expiry` on every call, including the one that would
/// cross the threshold, so pre-expiry approvals do not carry it through.
#[test]
fn intent_expiring_between_second_to_last_and_final_approval_is_rejected() {
    use soroban_sdk::testutils::Ledger as _;

    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(MultiSigContract, ());
    let client = MultiSigContractClient::new(&env, &contract_id);
    let owner1 = Address::generate(&env);
    let owner2 = Address::generate(&env);
    let owner3 = Address::generate(&env);
    client.initialize(
        &vec![&env, owner1.clone(), owner2.clone(), owner3.clone()],
        &3,
    );

    let target = Address::generate(&env);
    env.ledger().set_timestamp(1_000);
    let id = client.propose(
        &owner1,
        &target,
        &Symbol::new(&env, "dummy"),
        &Bytes::new(&env),
        &2_000u64,
    );

    // Two of the three required approvals land before expiry.
    assert!(!client.approve(&owner1, &id));
    assert!(!client.approve(&owner2, &id));
    assert_eq!(client.get_intent(&id).approval_count, 2);

    // The expiry passes before the final, threshold-crossing approval.
    env.ledger().set_timestamp(2_001);
    assert_eq!(
        client.try_approve(&owner3, &id),
        Err(Ok(MultiSigError::IntentExpired)),
        "the final approval must be rejected once the intent has expired"
    );

    // Nothing executed and the late approval was not recorded.
    let intent = client.get_intent(&id);
    assert_eq!(intent.status, IntentStatus::Pending);
    assert_eq!(intent.approval_count, 2);
    assert!(!client.has_approved(&id, &owner3));
}

// ── #1091: owner-management events are distinctly named ────────────────────

/// Counts events emitted by `contract` whose first topic is `name`.
fn count_topic_events(env: &Env, contract: &Address, name: &str) -> u32 {
    use soroban_sdk::{testutils::Events as _, TryFromVal as _};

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

/// `add_owner`, `remove_owner` and `change_threshold` each publish their own
/// event name (`OwnerAdded` / `OwnerRemoved` / `ThresholdChanged`) rather
/// than a shared generic event, so an off-chain indexer can reconstruct
/// which governance action occurred from the topic alone. This pins those
/// names: renaming or merging any of them breaks this test.
#[test]
fn owner_management_actions_publish_distinctly_named_events() {
    let (env, contract_id, _owner, _second_owner) = setup();
    let client = MultiSigContractClient::new(&env, &contract_id);
    let new_owner = Address::generate(&env);

    client.add_owner(&new_owner);
    assert_eq!(count_topic_events(&env, &contract_id, "OwnerAdded"), 1);
    assert_eq!(count_topic_events(&env, &contract_id, "OwnerRemoved"), 0);
    assert_eq!(count_topic_events(&env, &contract_id, "ThresholdChanged"), 0);

    client.change_threshold(&1);
    assert_eq!(count_topic_events(&env, &contract_id, "ThresholdChanged"), 1);
    assert_eq!(count_topic_events(&env, &contract_id, "OwnerAdded"), 1);
    assert_eq!(count_topic_events(&env, &contract_id, "OwnerRemoved"), 0);

    client.remove_owner(&new_owner);
    assert_eq!(count_topic_events(&env, &contract_id, "OwnerRemoved"), 1);
    assert_eq!(count_topic_events(&env, &contract_id, "OwnerAdded"), 1);
    assert_eq!(count_topic_events(&env, &contract_id, "ThresholdChanged"), 1);
}

// ── #1092: calldata argument-count (arity) mismatch ────────────────────────

use soroban_sdk::{contract, contractimpl};

/// External target whose entry point takes exactly three arguments, used to
/// pin where an argument-count mismatch surfaces.
#[contract]
pub struct ArityMockTarget;

#[contractimpl]
impl ArityMockTarget {
    pub fn three_args(env: Env, a: u32, b: u32, c: u32) -> u32 {
        let sum = a + b + c;
        env.storage().instance().set(&Symbol::new(&env, "sum"), &sum);
        sum
    }

    pub fn last_sum(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&Symbol::new(&env, "sum"))
            .unwrap_or(0)
    }
}

/// Too *many* arguments for a self-targeting call: `change_threshold` takes
/// one argument, so calldata encoding two `Val`s is well-formed XDR (and
/// `propose` accepts it), but the threshold-crossing `approve` rejects it
/// with `InvalidCalldata` and the approval is reverted.
#[test]
fn self_call_calldata_with_too_many_args_rejected_at_threshold_approval() {
    use soroban_sdk::IntoVal as _;

    let (env, contract_id, owner, second_owner) = setup();
    let client = MultiSigContractClient::new(&env, &contract_id);

    let args: Vec<Val> = vec![&env, 2u32.into_val(&env), 3u32.into_val(&env)];
    let id = client.propose(
        &owner,
        &contract_id,
        &Symbol::new(&env, "change_threshold"),
        &args.to_xdr(&env),
        &u64::MAX,
    );

    assert!(!client.approve(&owner, &id));
    assert_eq!(
        client.try_approve(&second_owner, &id),
        Err(Ok(MultiSigError::InvalidCalldata)),
        "two encoded args for a one-parameter function must be rejected"
    );

    // The rejected approval reverted: threshold, status and count unchanged.
    assert_eq!(client.get_threshold(), 2);
    let intent = client.get_intent(&id);
    assert_eq!(intent.status, IntentStatus::Pending);
    assert_eq!(intent.approval_count, 1);
    assert!(!client.has_approved(&id, &second_owner));
}

/// Too *few* arguments for an external call (the #941 gap, arity slice):
/// `decode_calldata` only checks XDR well-formedness, so calldata encoding
/// two `Val`s for a three-parameter function is accepted by `propose` and
/// collects approvals normally; the mismatch surfaces only at execution,
/// where the invocation fails and the intent is marked `Failed` without the
/// target ever running. The correctly-sized control intent executes.
#[test]
fn external_call_calldata_with_too_few_args_fails_at_execution_not_propose() {
    use soroban_sdk::IntoVal as _;

    let (env, contract_id, owner, second_owner) = setup();
    let client = MultiSigContractClient::new(&env, &contract_id);
    let target_id = env.register(ArityMockTarget, ());
    let target = ArityMockTargetClient::new(&env, &target_id);
    let function = Symbol::new(&env, "three_args");

    // Two encoded args for a three-parameter function.
    let short_args: Vec<Val> = vec![&env, 1u32.into_val(&env), 2u32.into_val(&env)];
    let id = client.propose(
        &owner,
        &target_id,
        &function,
        &short_args.to_xdr(&env),
        &u64::MAX,
    );
    assert_eq!(client.get_intent(&id).status, IntentStatus::Pending);

    assert!(!client.approve(&owner, &id));
    assert!(
        client.approve(&second_owner, &id),
        "the threshold-crossing approval is recorded; execution is attempted"
    );
    assert_eq!(
        client.get_intent(&id).status,
        IntentStatus::Failed,
        "the arity mismatch must fail the invocation, not execute it"
    );
    assert_eq!(target.last_sum(), 0, "the target must never have run");

    // Control: the same call with all three arguments executes.
    let full_args: Vec<Val> = vec![
        &env,
        1u32.into_val(&env),
        2u32.into_val(&env),
        3u32.into_val(&env),
    ];
    let control_id = client.propose(
        &owner,
        &target_id,
        &function,
        &full_args.to_xdr(&env),
        &u64::MAX,
    );
    assert!(!client.approve(&owner, &control_id));
    assert!(client.approve(&second_owner, &control_id));
    assert_eq!(client.get_intent(&control_id).status, IntentStatus::Executed);
    assert_eq!(target.last_sum(), 6);
}
