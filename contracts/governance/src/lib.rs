#![no_std]
//! # SoroStream Governance Contract
//!
//! On-chain governance for protocol parameter changes.
//!
//! ## Flow
//! 1. Any address holding >= `proposal_threshold` tokens calls `create_proposal`.
//! 2. Token holders call `vote` during the voting period.
//! 3. After the voting period ends, if quorum is met, anyone calls `queue` to start the timelock.
//! 4. After the 48-hour timelock the proposal is executable via `execute`.
//! 5. The guardian may `veto` a queued proposal before it executes.
//! A proposer may withdraw their proposal while it is still active.
//!
//! ## Voting power: read live, then escrowed (issue #1085)
//!
//! Token balances are **read live** — there is no snapshot at
//! `create_proposal` time and no cached weight:
//!
//! * `create_proposal` calls the token's `balance(proposer)` at that moment
//!   and compares it with `proposal_threshold`. Nothing is transferred or
//!   locked; the proposer keeps their tokens.
//! * `vote` calls `balance(voter)` at vote time, so tokens acquired after
//!   the proposal was created (but before voting) **do** count toward that
//!   voter's weight. The full live balance is then transferred into this
//!   contract as escrow and recorded per `(proposal_id, voter)`; that
//!   recorded amount is the vote weight and does not change afterwards.
//! * Because escrow happens at `vote`, a voter cannot increase their
//!   weight on a proposal they already voted on by acquiring more tokens:
//!   `vote` rejects a second vote with `AlreadyVoted`, and the escrowed
//!   tokens cannot be re-voted through another address. Newly acquired
//!   tokens can still be voted on *other* active proposals.
//! * `withdraw_vote_tokens` returns exactly the recorded escrowed amount
//!   once the voting period has ended; it does not re-read the balance.

#[cfg(test)]
mod test;
#[cfg(test)]
mod cost_bench;

use soroban_sdk::{
    contract, contractimpl, contracterror, contracttype, token, Address, Bytes, Env, Symbol, Val,
    Vec,
};

// ── Storage keys ─────────────────────────────────────────────────────────────

const ADMIN_KEY: &str = "admin";
const PENDING_ADMIN_KEY: &str = "pending_admin";
const GUARDIAN_KEY: &str = "guardian";
const PENDING_GUARDIAN_KEY: &str = "pending_guardian";
const TOKEN_KEY: &str = "token";
const PROPOSAL_THRESHOLD_KEY: &str = "p_thresh";
const QUORUM_KEY: &str = "quorum";
const VOTING_PERIOD_KEY: &str = "vp";
const TIMELOCK_PERIOD_KEY: &str = "tlp";
const PROPOSAL_COUNT_KEY: &str = "p_cnt";

const DEFAULT_VOTING_PERIOD: u64 = 7 * 24 * 60 * 60; // 7 days
const DEFAULT_TIMELOCK_PERIOD: u64 = 48 * 60 * 60;   // 48 hours
const MIN_VOTING_PERIOD: u64 = 24 * 60 * 60;         // 1 day
const MIN_TIMELOCK_PERIOD: u64 = 48 * 60 * 60;       // 48 hours
const MAX_GOVERNANCE_PERIOD: u64 = 365 * 24 * 60 * 60; // 1 year

// ── Types ─────────────────────────────────────────────────────────────────────

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProposalStatus {
    /// Voting is open.
    Active,
    /// Voting ended but quorum was not reached.
    Defeated,
    /// Quorum reached; waiting out the timelock.
    Queued,
    /// Timelock elapsed; proposal executed.
    Executed,
    /// Vetoed by the guardian during the timelock.
    Vetoed,
    /// Execution was attempted but the target invocation failed; retryable via `execute`.
    Failed,
    /// Withdrawn by its proposer before voting ended.
    Cancelled,
}

#[contracttype]
#[derive(Clone, Debug)]
pub struct Proposal {
    pub id: u64,
    pub proposer: Address,
    /// Target contract to invoke on execution.
    pub target: Address,
    /// Function name to call on the target.
    pub function: Symbol,
    /// Snapshot of the quorum required for this proposal.
    pub quorum: u64,
    /// Snapshot of the timelock period applied when this proposal is queued.
    pub timelock_period: u64,
    /// Guardian authorized to veto this proposal.
    pub guardian: Address,
    /// Typed arguments passed to the target; empty means no arguments.
    pub calldata: Vec<Val>,
    pub status: ProposalStatus,
    /// Ledger timestamp when voting opened.
    pub vote_start: u64,
    /// Ledger timestamp when voting closes.
    pub vote_end: u64,
    /// Ledger timestamp after which execution is allowed (0 until queued).
    pub eta: u64,
    /// Total yes-vote weight.
    pub votes_for: u64,
    /// Total no-vote weight.
    pub votes_against: u64,
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum GovernanceError {
    NotInitialized = 1,
    AlreadyInitialized = 2,
    NotAdmin = 3,
    NotGuardian = 4,
    ProposalNotFound = 5,
    VotingNotActive = 6,
    AlreadyVoted = 7,
    QuorumNotReached = 8,
    TimelockNotExpired = 9,
    ProposalNotQueued = 10,
    InsufficientTokens = 11,
    InvalidParam = 12,
    InvokeFailed = 13,
    NoVoteToWithdraw = 14,
    NotProposer = 15,
    ProposalNotActive = 16,
}

// ── Storage helpers ───────────────────────────────────────────────────────────

fn read_admin(env: &Env) -> Option<Address> {
    env.storage().instance().get(&Symbol::new(env, ADMIN_KEY))
}

fn read_pending_admin(env: &Env) -> Option<Address> {
    env.storage().instance().get(&Symbol::new(env, PENDING_ADMIN_KEY))
}

fn read_pending_guardian(env: &Env) -> Option<Address> {
    env.storage().instance().get(&Symbol::new(env, PENDING_GUARDIAN_KEY))
}

fn check_admin(env: &Env) -> Result<Address, GovernanceError> {
    let admin = read_admin(env).ok_or(GovernanceError::NotInitialized)?;
    admin.require_auth();
    Ok(admin)
}

fn proposal_key(id: u64) -> u64 {
    id
}

fn save_proposal(env: &Env, proposal: &Proposal) {
    env.storage().persistent().set(&proposal_key(proposal.id), proposal);
}

fn load_proposal(env: &Env, id: u64) -> Option<Proposal> {
    env.storage().persistent().get(&proposal_key(id))
}

fn next_proposal_id(env: &Env) -> u64 {
    let key = Symbol::new(env, PROPOSAL_COUNT_KEY);
    let id: u64 = env.storage().instance().get(&key).unwrap_or(0u64);
    env.storage().instance().set(&key, &(id + 1));
    id
}

fn voted_key(env: &Env, proposal_id: u64, voter: &Address) -> (Symbol, u64, Address) {
    (Symbol::new(env, "voted"), proposal_id, voter.clone())
}

fn has_voted(env: &Env, proposal_id: u64, voter: &Address) -> bool {
    env.storage()
        .persistent()
        .get(&voted_key(env, proposal_id, voter))
        .unwrap_or(false)
}

fn mark_voted(env: &Env, proposal_id: u64, voter: &Address) {
    env.storage()
        .persistent()
        .set(&voted_key(env, proposal_id, voter), &true);
}

fn locked_balance_key(env: &Env, proposal_id: u64, voter: &Address) -> (Symbol, u64, Address) {
    (Symbol::new(env, "locked"), proposal_id, voter.clone())
}

fn get_u64(env: &Env, key: &str, default: u64) -> u64 {
    env.storage().instance().get(&Symbol::new(env, key)).unwrap_or(default)
}

// ── Contract ──────────────────────────────────────────────────────────────────

#[contract]
pub struct GovernanceContract;

#[allow(clippy::too_many_arguments)]
#[contractimpl]
impl GovernanceContract {
    /// Initialises the governance contract.
    ///
    /// * `token` — governance token used to check balances and vote weight.
    /// * `proposal_threshold` — minimum token balance required to create a proposal.
    /// * `quorum` — minimum total votes (for + against) required for a proposal to pass,
    ///   as an absolute token amount (not a share of supply); see "Quorum basis".
    /// * `voting_period` — seconds the voting window stays open (0 = default 7 days, max 1 year).
    /// * `timelock_period` — seconds between queue and execution (0 = default 48 h, max 1 year).
    #[allow(clippy::too_many_arguments)]
    pub fn initialize(
        env: Env,
        admin: Address,
        guardian: Address,
        token: Address,
        proposal_threshold: u64,
        quorum: u64,
        voting_period: u64,
        timelock_period: u64,
    ) -> Result<(), GovernanceError> {
        if read_admin(&env).is_some() {
            return Err(GovernanceError::AlreadyInitialized);
        }
        if voting_period > MAX_GOVERNANCE_PERIOD || timelock_period > MAX_GOVERNANCE_PERIOD {
            return Err(GovernanceError::InvalidParam);
        }
        env.storage().instance().set(&Symbol::new(&env, ADMIN_KEY), &admin);
        env.storage().instance().set(&Symbol::new(&env, GUARDIAN_KEY), &guardian);
        env.storage().instance().set(&Symbol::new(&env, TOKEN_KEY), &token);
        env.storage().instance().set(&Symbol::new(&env, PROPOSAL_THRESHOLD_KEY), &proposal_threshold);
        env.storage().instance().set(&Symbol::new(&env, QUORUM_KEY), &quorum);
        let vp = if voting_period == 0 { DEFAULT_VOTING_PERIOD } else { voting_period };
        let tlp = if timelock_period == 0 { DEFAULT_TIMELOCK_PERIOD } else { timelock_period };
        env.storage().instance().set(&Symbol::new(&env, VOTING_PERIOD_KEY), &vp);
        env.storage().instance().set(&Symbol::new(&env, TIMELOCK_PERIOD_KEY), &tlp);
        env.events().publish(
            (Symbol::new(&env, "GovernanceInitialized"),),
            (admin, guardian, token, proposal_threshold, quorum, vp, tlp),
        );
        Ok(())
    }

    /// Creates a new governance proposal.
    ///
    /// The proposer must hold at least `proposal_threshold` tokens.
    /// The balance is read live from the token contract at this moment;
    /// no tokens are escrowed and no balance snapshot is taken for voting
    /// (see the crate-level "Voting power" section, issue #1085).
    /// `calldata` must contain the XDR encoding of the target's `Vec<Val>` arguments,
    /// or be empty for a target function with no arguments.
    pub fn create_proposal(
        env: Env,
        proposer: Address,
        target: Address,
        function: Symbol,
        calldata: Vec<Val>,
    ) -> Result<u64, GovernanceError> {
        proposer.require_auth();

        let token: Address = env.storage().instance()
            .get(&Symbol::new(&env, TOKEN_KEY))
            .ok_or(GovernanceError::NotInitialized)?;
        let threshold = get_u64(&env, PROPOSAL_THRESHOLD_KEY, 0);

        let balance = token::Client::new(&env, &token).balance(&proposer);
        let balance = u64::try_from(balance).map_err(|_| GovernanceError::InvalidParam)?;
        if balance < threshold {
            return Err(GovernanceError::InsufficientTokens);
        }

        let now = env.ledger().timestamp();
        let voting_period = get_u64(&env, VOTING_PERIOD_KEY, DEFAULT_VOTING_PERIOD);
        let quorum = get_u64(&env, QUORUM_KEY, 0);
        let timelock_period = get_u64(&env, TIMELOCK_PERIOD_KEY, DEFAULT_TIMELOCK_PERIOD);
        let guardian: Address = env.storage().instance()
            .get(&Symbol::new(&env, GUARDIAN_KEY))
            .ok_or(GovernanceError::NotInitialized)?;

        let id = next_proposal_id(&env);
        let proposal = Proposal {
            id,
            proposer: proposer.clone(),
            target: target.clone(),
            function: function.clone(),
            quorum,
            timelock_period,
            guardian,
            calldata: calldata.clone(),
            status: ProposalStatus::Active,
            vote_start: now,
            vote_end: now.saturating_add(voting_period),
            eta: 0,
            votes_for: 0,
            votes_against: 0,
        };
        save_proposal(&env, &proposal);

        env.events().publish(
            (Symbol::new(&env, "ProposalCreated"), id),
            (
                proposer,
                target,
                function,
                now,
                proposal.vote_end,
                proposal.calldata.clone(),
            ),
        );

        Ok(id)
    }

    /// Casts a vote on an active proposal.
    ///
    /// Vote weight equals the voter's token balance when voting. Those tokens are
    /// held in escrow until the voting period ends, preventing them from being
    /// transferred and counted again through another address.
    ///
    /// # Reputation-free voting model (#920)
    ///
    /// SoroStream governance is deliberately **reputation-free**: a voter's
    /// weight is their current token balance at the moment they call `vote`,
    /// not a snapshot captured at [`create_proposal`] time. This differs from
    /// snapshot-based governance (Compound Bravo, OpenZeppelin Governor,
    /// Aragon) in two integrator-visible ways:
    ///
    /// 1. **Post-creation acquisitions count.** A voter who buys the token
    ///    *after* `create_proposal` has run but before `vote_end` votes with
    ///    their post-acquisition balance, not with whatever balance they
    ///    held at `vote_start`.
    /// 2. **The same tokens can vote on several proposals concurrently.**
    ///    Escrow is **per-proposal**, keyed by `(proposal_id, voter)`. Once
    ///    the voter has transferred their balance into the contract for
    ///    proposal A, the balance in their account returns to zero — but if
    ///    they re-fund their wallet during A's voting window they can vote
    ///    on proposal B with that re-funded balance. There is no global
    ///    lock across concurrently-active proposals.
    ///
    /// Integrators expecting one-token-one-vote-total semantics (the usual
    /// assumption from OZ-style governance) MUST serialize their proposals
    /// so no two active voting windows overlap, OR layer a snapshot of
    /// token balances into their UI/indexer to enforce the invariant
    /// off-chain. On-chain, this contract allows the behaviour above by
    /// design and will not be changed to a snapshot model without an
    /// explicit migration proposal.
    pub fn vote(
        env: Env,
        voter: Address,
        proposal_id: u64,
        support: bool,
    ) -> Result<(), GovernanceError> {
        voter.require_auth();

        let mut proposal = load_proposal(&env, proposal_id)
            .ok_or(GovernanceError::ProposalNotFound)?;

        let now = env.ledger().timestamp();
        if proposal.status != ProposalStatus::Active
            || now < proposal.vote_start
            || now > proposal.vote_end
        {
            return Err(GovernanceError::VotingNotActive);
        }

        if has_voted(&env, proposal_id, &voter) {
            return Err(GovernanceError::AlreadyVoted);
        }

        let token: Address = env.storage().instance()
            .get(&Symbol::new(&env, TOKEN_KEY))
            .ok_or(GovernanceError::NotInitialized)?;
        let token_client = token::Client::new(&env, &token);
        let balance = token_client.balance(&voter);
        let balance = u64::try_from(balance).map_err(|_| GovernanceError::InvalidParam)?;

        if balance > 0 {
            token_client.transfer(
                &voter,
                &env.current_contract_address(),
                &(balance as i128),
            );
        }
        env.storage()
            .persistent()
            .set(&locked_balance_key(&env, proposal_id, &voter), &balance);

        mark_voted(&env, proposal_id, &voter);

        if support {
            proposal.votes_for = proposal.votes_for.saturating_add(balance);
        } else {
            proposal.votes_against = proposal.votes_against.saturating_add(balance);
        }
        save_proposal(&env, &proposal);

        env.events().publish(
            (Symbol::new(&env, "VoteCast"), proposal_id),
            (voter, support, balance),
        );

        Ok(())
    }

    /// Returns escrowed voting tokens after the proposal's voting period ends.
    ///
    /// The amount returned is the balance recorded when `vote` escrowed the
    /// voter's tokens for this proposal — it is not re-read live from the
    /// token contract (see the crate-level "Voting power" section, #1085).
    pub fn withdraw_vote_tokens(
        env: Env,
        voter: Address,
        proposal_id: u64,
    ) -> Result<(), GovernanceError> {
        voter.require_auth();

        let proposal = load_proposal(&env, proposal_id)
            .ok_or(GovernanceError::ProposalNotFound)?;
        if proposal.status == ProposalStatus::Active
            && env.ledger().timestamp() <= proposal.vote_end
        {
            return Err(GovernanceError::VotingNotActive);
        }

        let key = locked_balance_key(&env, proposal_id, &voter);
        let balance: u64 = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(GovernanceError::NoVoteToWithdraw)?;
        env.storage().persistent().remove(&key);

        if balance > 0 {
            let token: Address = env.storage().instance()
                .get(&Symbol::new(&env, TOKEN_KEY))
                .ok_or(GovernanceError::NotInitialized)?;
            token::Client::new(&env, &token).transfer(
                &env.current_contract_address(),
                &voter,
                &(balance as i128),
            );
        }

        env.events().publish(
            (Symbol::new(&env, "VoteWithdrawn"), proposal_id),
            (voter, balance),
        );

        Ok(())
    }

    /// Queues a passed proposal into the timelock.
    ///
    /// Callable by anyone after voting ends. Fails if quorum was not reached or the
    /// proposal did not receive more yes votes than no votes.
    pub fn queue(env: Env, proposal_id: u64) -> Result<(), GovernanceError> {
        let mut proposal = load_proposal(&env, proposal_id)
            .ok_or(GovernanceError::ProposalNotFound)?;

        let now = env.ledger().timestamp();
        if proposal.status != ProposalStatus::Active || now <= proposal.vote_end {
            return Err(GovernanceError::VotingNotActive);
        }

        let total_votes = proposal.votes_for.saturating_add(proposal.votes_against);
        if total_votes < proposal.quorum || proposal.votes_for <= proposal.votes_against {
            // Soroban rolls back all storage writes made during an invocation
            // that returns `Err`, so the Defeated status would never persist
            // if we returned an error here. The call itself succeeds; the
            // proposal's outcome is just negative.
            proposal.status = ProposalStatus::Defeated;
            save_proposal(&env, &proposal);
            env.events().publish(
                (Symbol::new(&env, "ProposalDefeated"), proposal_id),
                (proposal.votes_for, proposal.votes_against, total_votes),
            );
            return Ok(());
        }

        proposal.eta = now.saturating_add(proposal.timelock_period);
        proposal.status = ProposalStatus::Queued;
        save_proposal(&env, &proposal);

        env.events().publish(
            (Symbol::new(&env, "ProposalQueued"), proposal_id),
            (proposal.eta,),
        );

        Ok(())
    }

    /// Executes a queued proposal after the timelock has elapsed.
    ///
    /// Callable by anyone. Invokes `proposal.function` on `proposal.target` with
    /// `proposal.calldata` — the proposer's own distinct typed `Vec<Val>` arguments,
    /// collected at `create_proposal` time — so a proposal can target a real entry
    /// point's actual parameter list directly, unlike the multi-sig's `approve`,
    /// which still forwards its intent's calldata as a single raw `Bytes` argument.
    ///
    /// The invocation still assumes the target returns `()`; a target returning
    /// `Result<_, StreamError>` (as the main stream contract's entry points do)
    /// fails the `T::Error` conversion and is treated as a failed execution
    /// (`ProposalStatus::Failed`) rather than a successful one.
    /// ## Atomicity (issue #1107)
    ///
    /// Soroban transactions are all-or-nothing: every storage write made by
    /// an invocation — including writes made by contracts it calls — either
    /// commits together when the top-level invocation succeeds, or is
    /// discarded together when it fails. Applied here, `execute` can never
    /// persist the target call's side effects without also persisting the
    /// `Executed` status write (which happens in this same invocation,
    /// after the target call returns `Ok`), and a failing target call
    /// leaves neither its own partial writes nor an `Executed` status
    /// behind. There is no interleaving in which one half is durable and
    /// the other is not.
    ///
    /// The corollary, learned from the earlier `queue()` bug, is a logic
    /// rule rather than a platform gap: code must never return `Err` while
    /// expecting writes made earlier in the same invocation to survive.
    /// That is why the failure branch below records `Failed` for the
    /// test harness / retry bookkeeping but callers must not rely on a
    /// status write surviving a top-level error return; retryability does
    /// not depend on it, since a proposal that never reached `Executed`
    /// remains executable.
    pub fn execute(env: Env, proposal_id: u64) -> Result<(), GovernanceError> {
        let mut proposal = load_proposal(&env, proposal_id)
            .ok_or(GovernanceError::ProposalNotFound)?;

        if proposal.status != ProposalStatus::Queued
            && proposal.status != ProposalStatus::Failed
        {
            return Err(GovernanceError::ProposalNotQueued);
        }

        let now = env.ledger().timestamp();
        if now < proposal.eta {
            return Err(GovernanceError::TimelockNotExpired);
        }

        let invoke_result = env.try_invoke_contract::<(), soroban_sdk::Error>(
            &proposal.target,
            &proposal.function,
            proposal.calldata.clone(),
        );

        match invoke_result {
            Ok(Ok(())) => {
                proposal.status = ProposalStatus::Executed;
                save_proposal(&env, &proposal);

                env.events().publish(
                    (Symbol::new(&env, "ProposalExecuted"), proposal_id),
                    (),
                );

                Ok(())
            }
            _ => {
                proposal.status = ProposalStatus::Failed;
                save_proposal(&env, &proposal);

                env.events().publish(
                    (Symbol::new(&env, "ProposalFailed"), proposal_id),
                    (),
                );

                Err(GovernanceError::InvokeFailed)
            }
        }
    }

    /// Vetoes a queued proposal. Only the guardian may call this.
    pub fn veto(env: Env, guardian: Address, proposal_id: u64) -> Result<(), GovernanceError> {
        guardian.require_auth();

        let mut proposal = load_proposal(&env, proposal_id)
            .ok_or(GovernanceError::ProposalNotFound)?;
        if guardian != proposal.guardian {
            return Err(GovernanceError::NotGuardian);
        }
        if proposal.status != ProposalStatus::Queued {
            return Err(GovernanceError::ProposalNotQueued);
        }

        proposal.status = ProposalStatus::Vetoed;
        save_proposal(&env, &proposal);

        env.events().publish(
            (Symbol::new(&env, "ProposalVetoed"), proposal_id),
            guardian,
        );

        Ok(())
    }

    /// Withdraws an active proposal. Only its proposer may cancel it.
    pub fn cancel_proposal(
        env: Env,
        proposer: Address,
        proposal_id: u64,
    ) -> Result<(), GovernanceError> {
        proposer.require_auth();

        let mut proposal = load_proposal(&env, proposal_id)
            .ok_or(GovernanceError::ProposalNotFound)?;
        if proposal.proposer != proposer {
            return Err(GovernanceError::NotProposer);
        }
        if proposal.status != ProposalStatus::Active {
            return Err(GovernanceError::ProposalNotActive);
        }
        // Once the voting window has closed, the proposal must be resolved by
        // queue() as Queued or Defeated rather than withdrawn by its proposer.
        if env.ledger().timestamp() > proposal.vote_end {
            return Err(GovernanceError::VotingNotActive);
        }

        proposal.status = ProposalStatus::Cancelled;
        save_proposal(&env, &proposal);
        env.events().publish(
            (Symbol::new(&env, "ProposalCancelled"), proposal_id),
            proposer,
        );

        Ok(())
    }

    /// Returns the full proposal struct.
    pub fn get_proposal(env: Env, proposal_id: u64) -> Result<Proposal, GovernanceError> {
        load_proposal(&env, proposal_id).ok_or(GovernanceError::ProposalNotFound)
    }

    /// Returns the total number of proposals ever created.
    pub fn proposal_count(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&Symbol::new(&env, PROPOSAL_COUNT_KEY))
            .unwrap_or(0u64)
    }

    /// Updates the guardian address immediately. Only admin may call this.
    ///
    /// # Warning
    /// This is an intentionally unsafe, single-step recovery path: a typo is
    /// applied immediately and can lock out the intended guardian. Routine
    /// transfers should use [`propose_guardian`] followed by
    /// [`accept_guardian`] so the new address must confirm the handoff.
    pub fn set_guardian(env: Env, new_guardian: Address) -> Result<(), GovernanceError> {
        let _admin = check_admin(&env)?;
        let key = Symbol::new(&env, GUARDIAN_KEY);
        let old: Address = env.storage().instance().get(&key).ok_or(GovernanceError::NotInitialized)?;
        env.storage().instance().set(&key, &new_guardian);
        env.events().publish((Symbol::new(&env, "GuardianSet"),), (old, new_guardian));
        Ok(())
    }

    /// Proposes a new guardian address. Only admin may call this.
    ///
    /// The proposed guardian must call [`accept_guardian`] to complete the
    /// two-step transfer, mirroring the admin propose/accept flow and avoiding
    /// an accidental lockout from a typo'd address.
    pub fn propose_guardian(env: Env, new_guardian: Address) -> Result<(), GovernanceError> {
        let _admin = check_admin(&env)?;
        env.storage()
            .instance()
            .set(&Symbol::new(&env, PENDING_GUARDIAN_KEY), &new_guardian);
        env.events().publish(
            (Symbol::new(&env, "GuardianTransferProposed"),),
            new_guardian,
        );
        Ok(())
    }

    /// Accepts the guardian role. The pending guardian must call this.
    pub fn accept_guardian(env: Env, accepted_by: Address) -> Result<(), GovernanceError> {
        accepted_by.require_auth();
        let pending = read_pending_guardian(&env)
            .ok_or(GovernanceError::NotInitialized)?;
        if accepted_by != pending {
            return Err(GovernanceError::NotAdmin);
        }
        env.storage().instance().set(&Symbol::new(&env, GUARDIAN_KEY), &accepted_by);
        env.storage().instance().remove(&Symbol::new(&env, PENDING_GUARDIAN_KEY));
        env.events().publish(
            (Symbol::new(&env, "GuardianTransferAccepted"),),
            accepted_by,
        );
        Ok(())
    }

    /// Updates the proposal threshold. Only admin may call this.
    ///
    /// `threshold` must be at least 1 (#1061): a threshold of 0 would let any
    /// address, including one holding no tokens, create proposals, so it is
    /// rejected as a misconfiguration with `InvalidParam`.
    pub fn set_proposal_threshold(env: Env, threshold: u64) -> Result<(), GovernanceError> {
        let _admin = check_admin(&env)?;
        if threshold == 0 {
            return Err(GovernanceError::InvalidParam);
        }
        let old = get_u64(&env, PROPOSAL_THRESHOLD_KEY, 0);
        env.storage().instance().set(&Symbol::new(&env, PROPOSAL_THRESHOLD_KEY), &threshold);
        env.events().publish((Symbol::new(&env, "ProposalThresholdUpdated"),), (old, threshold));
        Ok(())
    }

    /// Updates the quorum. Only admin may call this.
    ///
    /// `quorum` is an absolute token amount, not a share of supply. The new
    /// value applies only to proposals created after this call; open proposals
    /// keep the quorum snapshotted at their `create_proposal` (see "Quorum
    /// basis" in the module docs).
    pub fn set_quorum(env: Env, quorum: u64) -> Result<(), GovernanceError> {
        let _admin = check_admin(&env)?;
        let old = get_u64(&env, QUORUM_KEY, 0);
        env.storage().instance().set(&Symbol::new(&env, QUORUM_KEY), &quorum);
        env.events().publish((Symbol::new(&env, "QuorumUpdated"),), (old, quorum));
        Ok(())
    }

    /// Updates the voting period in seconds. Only admin may call this.
    ///
    /// `seconds` must be at least `MIN_VOTING_PERIOD` (1 day) and at most
    /// `MAX_GOVERNANCE_PERIOD` (1 year); otherwise `InvalidParam` is returned.
    pub fn set_voting_period(env: Env, seconds: u64) -> Result<(), GovernanceError> {
        let _admin = check_admin(&env)?;
        if seconds < MIN_VOTING_PERIOD || seconds > MAX_GOVERNANCE_PERIOD {
            return Err(GovernanceError::InvalidParam);
        }
        let old = get_u64(&env, VOTING_PERIOD_KEY, DEFAULT_VOTING_PERIOD);
        env.storage().instance().set(&Symbol::new(&env, VOTING_PERIOD_KEY), &seconds);
        env.events().publish((Symbol::new(&env, "VotingPeriodUpdated"),), (old, seconds));
        Ok(())
    }

    /// Updates the timelock period in seconds. Only admin may call this.
    ///
    /// `seconds` must be at least `MIN_TIMELOCK_PERIOD` (48 hours) and at most
    /// `MAX_GOVERNANCE_PERIOD` (1 year); otherwise `InvalidParam` is returned.
    pub fn set_timelock_period(env: Env, seconds: u64) -> Result<(), GovernanceError> {
        let _admin = check_admin(&env)?;
        if seconds < MIN_TIMELOCK_PERIOD || seconds > MAX_GOVERNANCE_PERIOD {
            return Err(GovernanceError::InvalidParam);
        }
        let old = get_u64(&env, TIMELOCK_PERIOD_KEY, DEFAULT_TIMELOCK_PERIOD);
        env.storage().instance().set(&Symbol::new(&env, TIMELOCK_PERIOD_KEY), &seconds);
        env.events().publish((Symbol::new(&env, "TimelockPeriodUpdated"),), (old, seconds));
        Ok(())
    }

    /// Proposes a new admin. Only admin may call this.
    pub fn propose_admin(env: Env, new_admin: Address) -> Result<(), GovernanceError> {
        let _admin = check_admin(&env)?;
        env.storage().instance().set(&Symbol::new(&env, PENDING_ADMIN_KEY), &new_admin);
        env.events().publish(
            (Symbol::new(&env, "AdminTransferProposed"),),
            new_admin,
        );
        Ok(())
    }

    /// Accepts the admin role. The pending admin must call this.
    pub fn accept_admin(env: Env, accepted_by: Address) -> Result<(), GovernanceError> {
        accepted_by.require_auth();
        let pending = read_pending_admin(&env)
            .ok_or(GovernanceError::NotInitialized)?;
        if accepted_by != pending {
            return Err(GovernanceError::NotAdmin);
        }
        env.storage().instance().set(&Symbol::new(&env, ADMIN_KEY), &accepted_by);
        env.storage().instance().remove(&Symbol::new(&env, PENDING_ADMIN_KEY));
        env.events().publish(
            (Symbol::new(&env, "AdminTransferAccepted"),),
            accepted_by,
        );
        Ok(())
    }
}

#[cfg(test)]
mod embedded_test {
    use super::*;
    use soroban_sdk::testutils::{Address as _, Ledger};
    use soroban_sdk::token::StellarAssetClient;
    use soroban_sdk::{Address, Env, Vec};

    fn setup() -> (Env, Address, Address) {
        let env = Env::default();
        env.mock_all_auths();
        let contract_id = env.register(GovernanceContract, ());
        let admin = Address::generate(&env);
        let guardian = Address::generate(&env);
        let token_admin = Address::generate(&env);
        let token_id = env
            .register_stellar_asset_contract_v2(token_admin.clone())
            .address();
        let c = GovernanceContractClient::new(&env, &contract_id);
        c.initialize(&admin, &guardian, &token_id, &100u64, &10u64, &0u64, &0u64);
        (env, contract_id, token_id)
    }

    #[test]
    fn test_queue_on_already_defeated_proposal_rejected() {
        let (env, contract_id, token_id) = setup();
        let c = GovernanceContractClient::new(&env, &contract_id);
        let proposer = Address::generate(&env);
        StellarAssetClient::new(&env, &token_id).mint(&proposer, &1000);

        let target = Address::generate(&env);
        let function = Symbol::new(&env, "dummy");
        let calldata: Vec<Val> = Vec::new(&env);

        env.ledger().set_timestamp(1000);
        let proposal_id = c.create_proposal(&proposer, &target, &function, &calldata);

        // advance time past the end of the voting period
        env.ledger().set_timestamp(10_000_000);

        // first queue: no votes cast, quorum not reached -> proposal defeated.
        // The call itself succeeds (Ok); the proposal's resolved outcome is
        // Defeated, which persists because Soroban rolls back storage writes
        // on an Err return.
        let result = c.try_queue(&proposal_id);
        assert_eq!(result, Ok(Ok(())));
        let proposal = c.get_proposal(&proposal_id);
        assert_eq!(proposal.status, ProposalStatus::Defeated);

        // second queue on an already-defeated proposal -> VotingNotActive,
        // quorum is not re-evaluated
        let result = c.try_queue(&proposal_id);
        assert_eq!(result, Err(Ok(GovernanceError::VotingNotActive)));
    }
}
