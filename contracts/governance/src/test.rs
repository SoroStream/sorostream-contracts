#![cfg(test)]

extern crate std;

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Events, Ledger},
    Address, Env, IntoVal, TryFromVal,
};
use sorostream_treasury::{TreasuryContract, TreasuryContractClient};

fn env_with_auth() -> Env {
    let env = Env::default();
    env.mock_all_auths();
    env
}

fn default_token(env: &Env) -> Address {
    Address::generate(env)
}

/// Target contract for the execute() atomicity test (issue #1107). `write`
/// records a side effect; `write_then_fail` records the same side effect
/// and then panics, so a test can observe whether the write survived.
#[soroban_sdk::contract]
pub struct AtomicityTarget;

#[soroban_sdk::contractimpl]
impl AtomicityTarget {
    pub fn write(env: Env) {
        let writes: u32 = env.storage().instance().get(&"writes").unwrap_or(0);
        env.storage().instance().set(&"writes", &(writes + 1));
    }

    pub fn write_then_fail(env: Env) {
        let writes: u32 = env.storage().instance().get(&"writes").unwrap_or(0);
        env.storage().instance().set(&"writes", &(writes + 1));
        panic!("atomicity target failure");
    }

    pub fn writes(env: Env) -> u32 {
        env.storage().instance().get(&"writes").unwrap_or(0)
    }
}

/// Creates a proposal against `target`/`function`, votes it through with a
/// freshly minted voter (vote tokens are escrowed per proposal, so each
/// proposal needs its own voter), queues it, and advances the ledger to
/// its eta so it is immediately executable.
fn queued_proposal(
    env: &Env,
    c: &GovernanceContractClient,
    admin: &Address,
    token: &Address,
    target: &Address,
    function: &str,
) -> u64 {
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::new(env);
    let prop_id = c.create_proposal(
        admin,
        target,
        &soroban_sdk::Symbol::new(env, function),
        &calldata,
    );
    let voter = Address::generate(env);
    soroban_sdk::token::StellarAssetClient::new(env, token).mint(&voter, &1);
    c.vote(&voter, &prop_id, &true);
    let proposal = c.get_proposal(&prop_id);
    env.ledger().set_timestamp(proposal.vote_end + 1);
    c.queue(&prop_id);
    let queued = c.get_proposal(&prop_id);
    env.ledger().set_timestamp(queued.eta);
    prop_id
}

/// Issue #1107: execute() is atomic. A target call that writes and then
/// fails leaves neither its side effect nor an `Executed` status behind;
/// a target call that succeeds persists both its side effect and the
/// `Executed` status. There is no outcome where only one half is durable.
#[test]
fn test_execute_is_atomic_target_effects_and_status_together() {
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);
    let target_id = env.register(AtomicityTarget, ());
    let target = AtomicityTargetClient::new(&env, &target_id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();
    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &1u64, &1u64);
    env.ledger().set_timestamp(1_000);

    // Failure half: the target writes, then panics. Neither the write nor
    // an Executed status may persist.
    let failing = queued_proposal(&env, &c, &admin, &token, &target_id, "write_then_fail");
    let result = c.try_execute(&failing);
    assert_eq!(result, Err(Ok(GovernanceError::InvokeFailed)));
    assert_eq!(
        target.writes(),
        0,
        "a failed target call's writes must be rolled back"
    );
    assert_ne!(
        c.get_proposal(&failing).status,
        ProposalStatus::Executed,
        "a failed execution must not record Executed"
    );

    // Success half: the target write and the Executed status persist
    // together.
    let succeeding = queued_proposal(&env, &c, &admin, &token, &target_id, "write");
    c.execute(&succeeding);
    assert_eq!(target.writes(), 1);
    assert_eq!(c.get_proposal(&succeeding).status, ProposalStatus::Executed);
}

#[test]
fn test_set_guardian_single_step_still_works() {
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token = default_token(&env);

    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);

    let new_guardian = Address::generate(&env);
    c.set_guardian(&new_guardian);

    let stored: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&soroban_sdk::Symbol::new(&env, super::GUARDIAN_KEY))
    });
    assert_eq!(stored, Some(new_guardian));
}

#[test]
fn test_guardian_two_step_transfer() {
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token = default_token(&env);

    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);

    let new_guardian = Address::generate(&env);

    // No pending guardian before proposal.
    let pending: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&soroban_sdk::Symbol::new(&env, super::PENDING_GUARDIAN_KEY))
    });
    assert!(pending.is_none());

    // Admin proposes the new guardian.
    c.propose_guardian(&new_guardian);

    let pending: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&soroban_sdk::Symbol::new(&env, super::PENDING_GUARDIAN_KEY))
    });
    assert_eq!(pending, Some(new_guardian.clone()));

    // Guardian is not yet switched.
    let stored: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&soroban_sdk::Symbol::new(&env, super::GUARDIAN_KEY))
    });
    assert_eq!(stored, Some(guardian.clone()));

    // The pending guardian accepts, completing the two-step transfer.
    c.accept_guardian(&new_guardian);

    let stored: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&soroban_sdk::Symbol::new(&env, super::GUARDIAN_KEY))
    });
    assert_eq!(stored, Some(new_guardian));

    // Pending is cleared after acceptance.
    let pending: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&soroban_sdk::Symbol::new(&env, super::PENDING_GUARDIAN_KEY))
    });
    assert!(pending.is_none());
}

#[test]
fn test_accept_guardian_replay_after_success_fails() {
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();
    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);

    let new_guardian = Address::generate(&env);
    c.propose_guardian(&new_guardian);
    c.accept_guardian(&new_guardian);

    let replay = c.try_accept_guardian(&new_guardian);
    assert_eq!(replay, Err(Ok(GovernanceError::NotInitialized)));
}

#[test]
fn test_accept_guardian_without_proposal_fails() {
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token = default_token(&env);

    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);

    let new_guardian = Address::generate(&env);
    let result = c.try_accept_guardian(&new_guardian);
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, GovernanceError::NotInitialized),
        _ => panic!("expected NotInitialized"),
    }
}

#[test]
fn test_accept_guardian_wrong_caller_fails() {
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token = default_token(&env);

    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);

    let new_guardian = Address::generate(&env);
    let impostor = Address::generate(&env);

    c.propose_guardian(&new_guardian);

    let result = c.try_accept_guardian(&impostor);
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, GovernanceError::NotAdmin),
        _ => panic!("expected NotAdmin"),
    }
}

#[test]
fn test_cancel_after_voting_period_is_rejected() {
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();
    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);

    env.ledger().set_timestamp(1_000);
    let target = Address::generate(&env);
    let function = soroban_sdk::Symbol::new(&env, "noop");
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::new(&env);
    let proposal_id = c.create_proposal(&admin, &target, &function, &calldata);
    let proposal = c.get_proposal(&proposal_id);

    env.ledger().set_timestamp(proposal.vote_end + 1);
    let result = c.try_cancel_proposal(&admin, &proposal_id);
    assert_eq!(result, Err(Ok(GovernanceError::VotingNotActive)));
    assert_eq!(c.get_proposal(&proposal_id).status, ProposalStatus::Active);
}

#[test]
fn test_propose_guardian_twice_overwrites_pending() {
    // Issue #895: propose_guardian() unconditionally overwrites
    // PENDING_GUARDIAN_KEY, so a second proposal silently replaces the first
    // before either is accepted.
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token = default_token(&env);

    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);

    let first = Address::generate(&env);
    let second = Address::generate(&env);

    // Propose `first`, then propose `second` before `first` accepts.
    c.propose_guardian(&first);
    c.propose_guardian(&second);

    // The second proposal overwrote the first as the only pending guardian.
    let pending: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&soroban_sdk::Symbol::new(&env, super::PENDING_GUARDIAN_KEY))
    });
    assert_eq!(pending, Some(second.clone()));

    // `first` is no longer pending, so accepting as `first` fails.
    let result = c.try_accept_guardian(&first);
    assert!(result.is_err());
    match result {
        Err(Ok(e)) => assert_eq!(e, GovernanceError::NotAdmin),
        _ => panic!("expected NotAdmin"),
    }

    // `second` is the only address accept_guardian will honor.
    c.accept_guardian(&second);

    let stored: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&soroban_sdk::Symbol::new(&env, super::GUARDIAN_KEY))
    });
    assert_eq!(stored, Some(second));

    // Pending is cleared after acceptance.
    let pending: Option<Address> = env.as_contract(&id, || {
        env.storage()
            .instance()
            .get(&soroban_sdk::Symbol::new(&env, super::PENDING_GUARDIAN_KEY))
    });
    assert!(pending.is_none());
}

#[test]
fn test_queue_quorum_boundary_evenly_split() {
    // Issue #824: Test boundary where total_votes exactly equals quorum
    // but votes_for equals votes_against (tie at exactly quorum threshold).
    // The queue() function requires: total_votes >= quorum AND votes_for > votes_against
    // This test ensures the proposal is Defeated, not accidentally passed.
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();
    let quorum = 4u64; // Set quorum to 4 votes

    c.initialize(&admin, &guardian, &token, &0u64, &quorum, &0u64, &0u64);
    env.ledger().set_timestamp(1000);

    let target = Address::generate(&env);
    let function = soroban_sdk::Symbol::new(&env, "dummy");
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::new(&env);

    // Create a proposal: total_votes = 4 (exactly at quorum), split 2 for / 2 against
    let prop_id = c.create_proposal(&admin, &target, &function, &calldata);

    // Vote 2 for, 2 against (exactly equal, exactly at quorum). Each voter's
    // weight equals their token balance, so mint 1 token (1 unit of weight)
    // to each before voting.
    let voter1 = Address::generate(&env);
    let voter2 = Address::generate(&env);
    let voter3 = Address::generate(&env);
    let voter4 = Address::generate(&env);
    let stellar_asset = soroban_sdk::token::StellarAssetClient::new(&env, &token);
    for voter in [&voter1, &voter2, &voter3, &voter4] {
        stellar_asset.mint(voter, &1);
    }

    c.vote(&voter1, &prop_id, &true); // vote_for
    c.vote(&voter2, &prop_id, &true); // vote_for
    c.vote(&voter3, &prop_id, &false); // vote_against
    c.vote(&voter4, &prop_id, &false); // vote_against

    // Advance past the voting period, then try to queue: the call succeeds
    // (Ok), but the proposal resolves to Defeated, not Queued, because
    // votes_for (2) == votes_against (2), tie not strictly >.
    env.ledger()
        .set_timestamp(env.ledger().timestamp() + 1_000_000);
    let result = c.try_queue(&prop_id);
    assert_eq!(result, Ok(Ok(())));
    let proposal = c.get_proposal(&prop_id);
    assert_eq!(
        proposal.status,
        ProposalStatus::Defeated,
        "Tied proposal at quorum boundary should be Defeated, not Queued"
    );
}

#[test]
fn test_execute_failed_proposal_can_be_retried_successfully() {
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();
    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &1u64, &1u64);
    env.ledger().set_timestamp(1_000);

    // The first execution targets accept_guardian before any pending transfer
    // exists, so it fails. The admin then creates the pending transfer and the
    // same proposal succeeds on its second execution.
    let new_guardian = Address::generate(&env);
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> =
        soroban_sdk::Vec::from_array(&env, [new_guardian.clone().into_val(&env)]);
    let prop_id = c.create_proposal(
        &admin,
        &id,
        &soroban_sdk::Symbol::new(&env, "accept_guardian"),
        &calldata,
    );

    let stellar_asset = soroban_sdk::token::StellarAssetClient::new(&env, &token);
    stellar_asset.mint(&admin, &1);
    c.vote(&admin, &prop_id, &true);
    let proposal = c.get_proposal(&prop_id);
    env.ledger().set_timestamp(proposal.vote_end + 1);
    c.queue(&prop_id);
    let queued = c.get_proposal(&prop_id);
    env.ledger().set_timestamp(queued.eta);

    let first = c.try_execute(&prop_id);
    assert_eq!(first, Err(Ok(GovernanceError::InvokeFailed)));
    assert_eq!(c.get_proposal(&prop_id).status, ProposalStatus::Failed);

    c.propose_guardian(&new_guardian);
    c.execute(&prop_id);
    assert_eq!(c.get_proposal(&prop_id).status, ProposalStatus::Executed);

    let executed_event = env.events().all().iter().any(|(address, topics, _)| {
        if address != id {
            return false;
        }
        topics
            .get(0)
            .and_then(|topic| soroban_sdk::Symbol::try_from_val(&env, &topic).ok())
            == Some(soroban_sdk::Symbol::new(&env, "ProposalExecuted"))
    });
    assert!(executed_event);
}

#[test]
fn test_withdraw_vote_tokens_twice_fails_with_no_vote_to_withdraw() {
    // Issue #983: withdraw_vote_tokens removes the locked_balance_key entry
    // immediately after reading it, so a second withdrawal for the same
    // voter/proposal pair must fail with NoVoteToWithdraw.
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);
    env.ledger().set_timestamp(1000);

    let target = Address::generate(&env);
    let function = soroban_sdk::Symbol::new(&env, "dummy");
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::new(&env);
    let prop_id = c.create_proposal(&admin, &target, &function, &calldata);

    let voter = Address::generate(&env);
    let stellar_asset = soroban_sdk::token::StellarAssetClient::new(&env, &token);
    let token_client = soroban_sdk::token::Client::new(&env, &token);
    stellar_asset.mint(&voter, &100);

    c.vote(&voter, &prop_id, &true);
    assert_eq!(token_client.balance(&voter), 0);
    assert_eq!(token_client.balance(&id), 100);

    // Move past vote_end so withdrawal is permitted.
    let proposal = c.get_proposal(&prop_id);
    env.ledger().set_timestamp(proposal.vote_end + 1);

    // First withdrawal succeeds and returns the escrowed tokens.
    c.withdraw_vote_tokens(&voter, &prop_id);
    assert_eq!(token_client.balance(&voter), 100);
    assert_eq!(token_client.balance(&id), 0);

    // The locked balance entry has been removed from persistent storage.
    let locked: Option<u64> = env.as_contract(&id, || {
        env.storage()
            .persistent()
            .get(&super::locked_balance_key(&env, prop_id, &voter))
    });
    assert!(locked.is_none());

    // Second withdrawal for the same voter/proposal fails.
    let result = c.try_withdraw_vote_tokens(&voter, &prop_id);
    assert_eq!(result, Err(Ok(GovernanceError::NoVoteToWithdraw)));

    // Balances are unchanged by the failed second call.
    assert_eq!(token_client.balance(&voter), 100);
    assert_eq!(token_client.balance(&id), 0);
}

#[test]
fn test_veto_by_proposer_who_is_not_guardian_is_rejected() {
    // Issue #919: `veto()` rejects any caller who is not the guardian with
    // `GovernanceError::NotGuardian`. Being the proposer grants no special
    // veto rights — this test pins that invariant by having the proposer
    // (a distinct address from the guardian) attempt to veto their own
    // queued proposal.
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let proposer = Address::generate(&env);
    assert_ne!(
        proposer, guardian,
        "test setup error: proposer and guardian must be distinct addresses"
    );
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);
    env.ledger().set_timestamp(1000);

    // Fund the proposer so `create_proposal` clears the threshold check
    // (threshold is 0 here, but minting makes the intent explicit).
    let stellar_asset = soroban_sdk::token::StellarAssetClient::new(&env, &token);
    stellar_asset.mint(&proposer, &1);

    let target = Address::generate(&env);
    let function = soroban_sdk::Symbol::new(&env, "dummy");
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::new(&env);
    let prop_id = c.create_proposal(&proposer, &target, &function, &calldata);

    // Drive the proposal through voting into Queued so veto has a
    // non-terminal proposal to act on. Mint to the proposer again (balance
    // was escrowed during their own vote, if any) and cast one vote_for.
    c.vote(&proposer, &prop_id, &true);
    env.ledger()
        .set_timestamp(env.ledger().timestamp() + 1_000_000);
    c.queue(&prop_id);
    let queued = c.get_proposal(&prop_id);
    assert_eq!(queued.status, ProposalStatus::Queued);

    // The proposer attempts to veto their own proposal — must fail with
    // NotGuardian. Any other outcome means `veto()` is granting veto
    // authority to the proposer, which the guardian-only check forbids.
    let result = c.try_veto(&proposer, &prop_id);
    assert_eq!(result, Err(Ok(GovernanceError::NotGuardian)));

    // Status unchanged; the failed veto did not advance the proposal state.
    let unchanged = c.get_proposal(&prop_id);
    assert_eq!(unchanged.status, ProposalStatus::Queued);

    // Control check: the guardian CAN veto the same proposal, proving the
    // rejection above was specifically about the caller's identity and not
    // about the proposal being in an unvetoable state.
    c.veto(&guardian, &prop_id);
    let vetoed = c.get_proposal(&prop_id);
    assert_eq!(vetoed.status, ProposalStatus::Vetoed);
}

#[test]
fn test_execute_respects_snapshotted_timelock_period() {
    // Issue #973: create_proposal snapshots timelock_period onto the proposal
    // at creation time. execute() uses proposal.eta (set by queue() as
    // now + proposal.timelock_period), so shortening the global timelock
    // after creation must not allow early execution.
    //
    // Scenario:
    //   1. Initialize with a long timelock (4 days).
    //   2. Create a proposal — it snapshots timelock = 4 days.
    //   3. Shorten the global timelock to the minimum (48 h).
    //   4. Vote and queue the proposal — eta = queue_time + 4 days.
    //   5. Advance past 48 h but before 4 days → execute must fail.
    //   6. Advance past 4 days → execute must succeed.
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    // 4 days expressed in seconds.
    let long_timelock: u64 = 4 * 24 * 60 * 60;
    // MIN_TIMELOCK_PERIOD = 48 h = 172 800 s.
    let short_timelock: u64 = 48 * 60 * 60;

    c.initialize(
        &admin,
        &guardian,
        &token,
        &0u64,
        &0u64,
        &0u64,
        &long_timelock,
    );

    env.ledger().set_timestamp(1_000);

    // Build a proposal targeting `initialize` on a fresh governance contract
    // instance. `initialize` on a new (un-initialized) contract always
    // succeeds and returns `Ok(())`, which try_invoke_contract::<(), _>
    // decodes as Ok(Ok(())), so execute() sets status = Executed cleanly.
    let target_id = env.register(GovernanceContract, ());
    let target_client = GovernanceContractClient::new(&env, &target_id);
    // The target contract must NOT be initialized before the proposal executes;
    // keep this reference only to show the contract is freshly registered.
    let _ = target_client;

    let new_admin_for_target = Address::generate(&env);
    let new_guardian_for_target = Address::generate(&env);
    let token_for_target = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();
    let function = soroban_sdk::Symbol::new(&env, "initialize");
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::from_array(
        &env,
        [
            new_admin_for_target.into_val(&env),
            new_guardian_for_target.into_val(&env),
            token_for_target.into_val(&env),
            0u64.into_val(&env),
            0u64.into_val(&env),
            0u64.into_val(&env),
            0u64.into_val(&env),
        ],
    );

    let prop_id = c.create_proposal(&admin, &target_id, &function, &calldata);
    let created = c.get_proposal(&prop_id);
    assert_eq!(created.timelock_period, long_timelock);

    // Shorten the global timelock to 48 h (the minimum allowed).
    c.set_timelock_period(&short_timelock);

    // Cast a vote and queue the proposal.
    let voter = Address::generate(&env);
    let stellar_asset = soroban_sdk::token::StellarAssetClient::new(&env, &token);
    stellar_asset.mint(&voter, &1);
    c.vote(&voter, &prop_id, &true);

    let vote_end = c.get_proposal(&prop_id).vote_end;
    env.ledger().set_timestamp(vote_end + 1);
    c.queue(&prop_id);

    let queued = c.get_proposal(&prop_id);
    assert_eq!(queued.status, ProposalStatus::Queued);
    // eta must reflect the snapshotted long timelock, not the new short one.
    assert_eq!(queued.eta, vote_end + 1 + long_timelock);

    // Advance past the new short global timelock, but still before the
    // proposal's snapshotted eta.
    let after_short = vote_end + 1 + short_timelock + 1;
    env.ledger().set_timestamp(after_short);
    assert!(
        after_short < queued.eta,
        "test setup: after_short must be before eta"
    );
    let early = c.try_execute(&prop_id);
    assert_eq!(
        early,
        Err(Ok(GovernanceError::TimelockNotExpired)),
        "execute() must respect the proposal's snapshotted timelock, not the shortened global one"
    );

    // Advance past the proposal's own eta and confirm execution succeeds.
    env.ledger().set_timestamp(queued.eta);
    c.execute(&prop_id);
    assert_eq!(c.get_proposal(&prop_id).status, ProposalStatus::Executed);
}

#[test]
fn test_cancel_proposal_then_withdraw_vote_tokens_regression_889() {
    // Regression for issue #889: vote_end gating inconsistency between
    // cancel_proposal and withdraw_vote_tokens.
    //
    // cancel_proposal blocks cancellation once now > vote_end (VotingNotActive),
    // but withdraw_vote_tokens gates on `status == Active && now <= vote_end`.
    // After cancel_proposal sets status = Cancelled, the status check in
    // withdraw_vote_tokens evaluates to false regardless of the timestamp,
    // so the voter can recover escrowed tokens immediately — before vote_end —
    // without waiting for the voting window to close.
    //
    // This test pins that observable behavior: the voter's withdrawal succeeds
    // in the same timestamp context as the cancellation, before vote_end.
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let proposer = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);
    env.ledger().set_timestamp(1_000);

    // Fund the proposer (threshold = 0, so any balance works; keep it minimal).
    let stellar_asset = soroban_sdk::token::StellarAssetClient::new(&env, &token);
    stellar_asset.mint(&proposer, &1);

    let target = Address::generate(&env);
    let function = soroban_sdk::Symbol::new(&env, "dummy");
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::new(&env);
    let prop_id = c.create_proposal(&proposer, &target, &function, &calldata);

    // A voter casts a vote while the proposal is still Active.
    let voter = Address::generate(&env);
    let token_client = soroban_sdk::token::Client::new(&env, &token);
    stellar_asset.mint(&voter, &50);
    c.vote(&voter, &prop_id, &true);
    assert_eq!(
        token_client.balance(&voter),
        0,
        "tokens escrowed after voting"
    );
    assert_eq!(token_client.balance(&id), 50); // voter's escrowed tokens only; proposer did not vote

    // Confirm we are still before vote_end.
    let proposal = c.get_proposal(&prop_id);
    assert!(
        env.ledger().timestamp() < proposal.vote_end,
        "cancellation must happen before vote_end"
    );

    // Proposer cancels the proposal while voting is still open.
    c.cancel_proposal(&proposer, &prop_id);
    assert_eq!(c.get_proposal(&prop_id).status, ProposalStatus::Cancelled);

    // The voter withdraws their escrowed tokens. At this point we are still
    // before vote_end, but status is Cancelled (not Active), so
    // withdraw_vote_tokens' gate (`status == Active && now <= vote_end`)
    // evaluates to false and the withdrawal is allowed immediately.
    // Issue #889: this asymmetry means the voter does not need to wait for
    // vote_end when the proposer cancels early — which is the observed
    // behavior this test documents.
    let result = c.try_withdraw_vote_tokens(&voter, &prop_id);
    assert_eq!(
        result,
        Ok(Ok(())),
        "voter must be able to withdraw immediately after cancel_proposal, before vote_end (#889)"
    );
    assert_eq!(
        token_client.balance(&voter),
        50,
        "escrowed tokens returned to voter"
    );
}

#[test]
fn test_queue_with_zero_quorum_snapshot_passes_on_any_positive_margin() {
    // Issue #921: `create_proposal` snapshots the governance-wide `quorum`
    // onto the proposal at creation time. If `quorum == 0` at creation,
    // `queue()`'s `total_votes < proposal.quorum` check is always false,
    // so the proposal can queue with any positive margin — including a
    // proposal where only one voter voted_for.
    //
    // Pins that:
    //   - the quorum check is NOT re-read at queue() time (raising the
    //     governance-wide quorum after creation does not retroactively
    //     block queuing);
    //   - the 0-vs-0 case still Defeats, because `votes_for <= votes_against`
    //     catches the tie.
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    // Initialize with quorum = 0 so proposals created now snapshot a
    // zero quorum requirement.
    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);
    env.ledger().set_timestamp(1000);

    let target = Address::generate(&env);
    let function = soroban_sdk::Symbol::new(&env, "dummy");
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::new(&env);
    let prop_id = c.create_proposal(&admin, &target, &function, &calldata);

    // Confirm the snapshot really did capture quorum = 0.
    let created = c.get_proposal(&prop_id);
    assert_eq!(created.quorum, 0);

    // One voter votes_for with balance 1; total_votes = 1, > 0 = quorum.
    let voter = Address::generate(&env);
    let stellar_asset = soroban_sdk::token::StellarAssetClient::new(&env, &token);
    stellar_asset.mint(&voter, &1);
    c.vote(&voter, &prop_id, &true);

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + 1_000_000);
    let result = c.try_queue(&prop_id);
    assert_eq!(result, Ok(Ok(())));
    let queued = c.get_proposal(&prop_id);
    assert_eq!(
        queued.status,
        ProposalStatus::Queued,
        "Proposal with zero-quorum snapshot and positive margin must queue"
    );

    // Second proposal: still zero-quorum, but nobody votes. `votes_for (0)
    // <= votes_against (0)` catches the tie and resolves to Defeated.
    env.ledger().set_timestamp(2000);
    let zero_votes_id = c.create_proposal(&admin, &target, &function, &calldata);
    let zero_created = c.get_proposal(&zero_votes_id);
    assert_eq!(zero_created.quorum, 0);

    env.ledger()
        .set_timestamp(env.ledger().timestamp() + 1_000_000);
    let result = c.try_queue(&zero_votes_id);
    assert_eq!(result, Ok(Ok(())));
    let zero_queued = c.get_proposal(&zero_votes_id);
    assert_eq!(
        zero_queued.status,
        ProposalStatus::Defeated,
        "Zero-quorum proposal with zero votes is a 0-vs-0 tie and must Defeat"
    );
}

/// Issue #1097: `proposal_count()` is the monotonic ID-assignment counter
/// (total proposals ever created), not an active-proposal count: neither
/// `cancel_proposal` nor `veto` may decrement it, and IDs keep advancing.
#[test]
fn test_proposal_count_stable_after_cancel_and_veto() {
    let env = env_with_auth();
    let id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &id);
    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env.register_stellar_asset_contract_v2(token_admin).address();
    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &0u64, &0u64);
    env.ledger().set_timestamp(1_000);

    let target = Address::generate(&env);
    let function = soroban_sdk::Symbol::new(&env, "noop");
    let calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::new(&env);

    // Cancel path.
    let cancelled_id = c.create_proposal(&admin, &target, &function, &calldata);
    assert_eq!(c.proposal_count(), 1);
    c.cancel_proposal(&admin, &cancelled_id);
    assert_eq!(c.get_proposal(&cancelled_id).status, ProposalStatus::Cancelled);
    assert_eq!(c.proposal_count(), 1, "cancel must not decrement the counter");

    // Veto path: pass and queue a second proposal, then veto it.
    let vetoed_id = c.create_proposal(&admin, &target, &function, &calldata);
    assert_eq!(vetoed_id, cancelled_id + 1);
    assert_eq!(c.proposal_count(), 2);
    let voter = Address::generate(&env);
    soroban_sdk::token::StellarAssetClient::new(&env, &token).mint(&voter, &1);
    c.vote(&voter, &vetoed_id, &true);
    env.ledger().set_timestamp(env.ledger().timestamp() + 1_000_000);
    c.queue(&vetoed_id);
    assert_eq!(c.get_proposal(&vetoed_id).status, ProposalStatus::Queued);
    c.veto(&guardian, &vetoed_id);
    assert_eq!(c.get_proposal(&vetoed_id).status, ProposalStatus::Vetoed);
    assert_eq!(c.proposal_count(), 2, "veto must not decrement the counter");

    // IDs continue from the counter, never reusing a removed proposal's id.
    let next_id = c.create_proposal(&admin, &target, &function, &calldata);
    assert_eq!(next_id, vetoed_id + 1);
    assert_eq!(c.proposal_count(), 3);
}

// ── Issue #1183 ──────────────────────────────────────────────────────────────

/// Queues a proposal whose calldata carries a single `Address` argument,
/// voting it through with a fresh voter and advancing the ledger to its eta
/// so it is immediately executable. Mirrors `queued_proposal`, which only
/// supports empty calldata.
fn queued_proposal_address_arg(
    env: &Env,
    c: &GovernanceContractClient,
    proposer: &Address,
    token: &Address,
    target: &Address,
    function: &str,
    arg: &Address,
) -> u64 {
    let mut calldata: soroban_sdk::Vec<soroban_sdk::Val> = soroban_sdk::Vec::new(env);
    calldata.push_back(arg.into_val(env));
    let prop_id = c.create_proposal(
        proposer,
        target,
        &soroban_sdk::Symbol::new(env, function),
        &calldata,
    );
    let voter = Address::generate(env);
    soroban_sdk::token::StellarAssetClient::new(env, token).mint(&voter, &1);
    c.vote(&voter, &prop_id, &true);
    let proposal = c.get_proposal(&prop_id);
    env.ledger().set_timestamp(proposal.vote_end + 1);
    c.queue(&prop_id);
    let queued = c.get_proposal(&prop_id);
    env.ledger().set_timestamp(queued.eta);
    prop_id
}

/// Reads treasury's `pending_admin` instance entry directly; the contract
/// exposes a getter for `admin` but not for the pending slot.
fn pending_admin(env: &Env, treasury: &Address) -> Option<Address> {
    env.as_contract(treasury, || {
        env.storage()
            .instance()
            .get(&Symbol::new(env, "pending_admin"))
    })
}

/// Issue #1183: both hops of treasury's two-step admin transfer execute
/// through `governance.execute()`.
///
/// Treasury is initialised with the *governance contract itself* as its
/// admin — the configuration in which a queued proposal is the only way to
/// move admin. Hop 1 proposes `propose_admin(new_admin)`, hop 2 proposes
/// `accept_admin(new_admin)`; after each `execute()` the proposal must be
/// `Executed` and treasury's state must reflect exactly that hop.
#[test]
fn test_governance_execute_transfers_treasury_admin_via_propose_and_accept() {
    let env = env_with_auth();
    // accept_admin does `require_auth(new_admin)` from inside the treasury
    // frame, which is not tied to the root invocation — that needs non-root
    // auth mocking (on-chain the pending admin signs this hop itself).
    env.mock_all_auths_allowing_non_root_auth();
    let gov_id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &gov_id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();

    let treasury_id = env.register(TreasuryContract, ());
    let treasury = TreasuryContractClient::new(&env, &treasury_id);
    treasury.initialize(&gov_id);

    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &1u64, &1u64);
    env.ledger().set_timestamp(1_000);

    let new_admin = Address::generate(&env);

    // Hop 1: propose_admin. Only the current admin may call it, and the
    // current admin *is* the invoker (the governance contract), so this is
    // precisely the call a governance proposal exists to make.
    let propose = queued_proposal_address_arg(
        &env,
        &c,
        &admin,
        &token,
        &treasury_id,
        "propose_admin",
        &new_admin,
    );
    c.execute(&propose);
    assert_eq!(
        c.get_proposal(&propose).status,
        ProposalStatus::Executed,
        "a successful target call must record Executed"
    );
    assert_eq!(
        pending_admin(&env, &treasury_id),
        Some(new_admin.clone()),
        "propose_admin must record the pending admin"
    );
    assert_eq!(
        treasury.get_admin().unwrap(),
        gov_id.clone(),
        "the handoff is two-step: propose_admin must not move admin yet"
    );

    // Hop 2: accept_admin, driven by a second proposal the same way.
    let accept = queued_proposal_address_arg(
        &env,
        &c,
        &admin,
        &token,
        &treasury_id,
        "accept_admin",
        &new_admin,
    );
    c.execute(&accept);
    assert_eq!(
        c.get_proposal(&accept).status,
        ProposalStatus::Executed,
        "accept_admin succeeding must record Executed"
    );
    assert_eq!(
        treasury.get_admin().unwrap(),
        new_admin.clone(),
        "accept_admin must complete the transfer"
    );
    assert_eq!(
        pending_admin(&env, &treasury_id),
        None,
        "accepting must clear the pending slot"
    );
}

/// Issue #1183, negative control: the same `propose_admin` proposal against a
/// treasury whose admin is *not* the governance contract fails inside
/// `execute()` — the target's auth check rejects the invoker — so no pending
/// admin is recorded and the proposal ends `Failed`, never `Executed`.
#[test]
fn test_governance_execute_rejected_when_treasury_admin_is_not_governance() {
    let env = env_with_auth();
    let gov_id = env.register(GovernanceContract, ());
    let c = GovernanceContractClient::new(&env, &gov_id);

    let admin = Address::generate(&env);
    let guardian = Address::generate(&env);
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();

    // Treasury owned by an outside admin: the governance contract is not
    // authorised to propose on its behalf.
    let outsider = Address::generate(&env);
    let treasury_id = env.register(TreasuryContract, ());
    let treasury = TreasuryContractClient::new(&env, &treasury_id);
    treasury.initialize(&outsider);

    c.initialize(&admin, &guardian, &token, &0u64, &0u64, &1u64, &1u64);
    env.ledger().set_timestamp(1_000);

    let new_admin = Address::generate(&env);
    let propose = queued_proposal_address_arg(
        &env,
        &c,
        &admin,
        &token,
        &treasury_id,
        "propose_admin",
        &new_admin,
    );

    assert_eq!(
        c.try_execute(&propose),
        Err(Ok(GovernanceError::InvokeFailed)),
        "execute must surface the target's rejection"
    );
    assert_ne!(
        c.get_proposal(&propose).status,
        ProposalStatus::Executed,
        "a rejected proposal must never be recorded as Executed (execute's own \
         Failed write is rolled back with its frame because it returns Err)"
    );
    assert_eq!(
        pending_admin(&env, &treasury_id),
        None,
        "a rejected proposal must leave no pending admin behind"
    );
    assert_eq!(
        treasury.get_admin().unwrap(),
        outsider.clone(),
        "the existing admin must be untouched"
    );
}
