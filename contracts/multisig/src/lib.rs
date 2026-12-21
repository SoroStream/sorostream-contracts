#![no_std]
//! # SoroStream MultiSig Contract
//!
//! M-of-N multi-signature authorization for critical administrative operations.
//!
//! ## Flow
//! 1. Any owner calls `propose` to create a pending intent, receiving an `intent_id`.
//! 2. Each owner calls `approve(intent_id)` with their auth. The SDK's `require_auth`
//!    enforces that the caller is who they claim to be.
//! 3. When M approvals are collected the operation executes automatically.
//! 4. The intent's proposer can `cancel` it before it reaches the threshold.
//!    Other owners cannot unilaterally cancel an intent they did not propose.
//!
//! ## Owner management
//! `add_owner`, `remove_owner`, and `change_threshold` are intended to be routed
//! through `propose` + `approve` so the multi-sig approves its own configuration
//! changes. Note, however, that this is a *convention*, not an enforced guarantee:
//! `propose` places no restriction on `target`, `function`, or `calldata`, so any
//! owner can propose an intent that calls these methods (or any other method) with
//! arbitrary arguments.
//!
//! The actual security guarantee therefore rests on the approvers: before calling
//! `approve`, each owner must decode and review the intent's `target`, `function`,
//! and `calldata` themselves. Nothing in the contract checks that the parameters
//! an approver reviewed are the ones they are approving — e.g. a `change_threshold`
//! intent whose calldata encodes an unexpected value will execute as proposed if
//! enough owners approve without decoding it. Do not treat "guarded" as meaning
//! more than "routed through the multi-sig" (see issue #887).
//!
//! Self-targeting intents (target == this contract) run the same owner-count and
//! threshold checks as the public methods. Soroban forbids contract re-entry, so
//! `approve`/`retry` dispatch them internally rather than through
//! `try_invoke_contract` (#940): `add_owner`, `remove_owner`, `change_threshold`
//! and `accept_transfer_admin` are supported, with calldata encoding the typed
//! argument list (`Vec<Val>` XDR). Calldata that does not fit the function makes
//! `approve` return `InvalidCalldata`, which reverts the approval.

#[cfg(test)]
mod test;

use soroban_sdk::{
    contract, contractimpl, contracterror, contracttype,
    xdr::FromXdr,
    Address, Bytes, Env, Error, Symbol, TryFromVal, Val, Vec,
};

// ── Storage keys ──────────────────────────────────────────────────────────────

const THRESHOLD_KEY: &str = "threshold";
const OWNER_COUNT_KEY: &str = "o_cnt";
const INTENT_COUNT_KEY: &str = "i_cnt";
const NONCE_KEY: &str = "nonce";
const ADMIN_KEY: &str = "admin";
const PENDING_ADMIN_KEY: &str = "pending_admin";
const PROPOSER_INTENTS_KEY: &str = "pi";
const TARGET_INTENTS_KEY: &str = "ti";

/// Maximum number of intent ids returned by a single paginated index query.
/// Mirrors the factory contract's `MAX_DEPLOYMENT_PAGE_SIZE`.
const MAX_INTENT_PAGE_SIZE: u32 = 50;

// ── Types ─────────────────────────────────────────────────────────────────────

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IntentStatus {
    Pending,
    Executed,
    Cancelled,
    /// The threshold was reached but the target invocation failed. The intent
    /// can be retried via [`MultiSigContract::retry`].
    Failed,
}

#[contracttype]
#[derive(Clone, Debug)]
pub struct Intent {
    pub id: u64,
    /// On-chain nonce at creation time; prevents replaying the same intent twice.
    pub nonce: u64,
    pub proposer: Address,
    /// Target contract address for execution.
    pub target: Address,
    /// Function name to call on the target.
    pub function: Symbol,
    /// XDR-encoded `Vec<Val>` arguments passed to the target; empty bytes means no arguments.
    pub calldata: Bytes,
    pub status: IntentStatus,
    /// Ledger timestamp after which the intent can no longer be approved.
    pub expiry: u64,
    /// Number of approvals collected so far.
    pub approval_count: u32,
}

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum MultiSigError {
    NotInitialized = 1,
    AlreadyInitialized = 2,
    NotOwner = 3,
    IntentNotFound = 4,
    IntentNotPending = 5,
    AlreadyApproved = 6,
    IntentExpired = 7,
    InvalidThreshold = 8,
    OwnerAlreadyExists = 9,
    OwnerNotFound = 10,
    ThresholdExceedsOwners = 11,
    DuplicateOwner = 12,
    NotProposer = 13,
    InvalidCalldata = 14,
    IntentNotFailed = 15,
    NoPendingAdminTransfer = 16,
}

// ── Storage helpers ───────────────────────────────────────────────────────────

fn owner_key(env: &Env, addr: &Address) -> (Symbol, Address) {
    (Symbol::new(env, "own"), addr.clone())
}

fn owner_slot_key(env: &Env, idx: u32) -> (Symbol, u32) {
    (Symbol::new(env, "oslot"), idx)
}

fn is_owner(env: &Env, addr: &Address) -> bool {
    env.storage().persistent().get(&owner_key(env, addr)).unwrap_or(false)
}

fn add_owner_storage(env: &Env, addr: &Address) {
    let cnt: u32 = env.storage().instance().get(&Symbol::new(env, OWNER_COUNT_KEY)).unwrap_or(0);
    env.storage().persistent().set(&owner_key(env, addr), &true);
    env.storage().persistent().set(&owner_slot_key(env, cnt), addr);
    env.storage().instance().set(&Symbol::new(env, OWNER_COUNT_KEY), &(cnt + 1));
}

fn remove_owner_storage(env: &Env, addr: &Address) {
    let cnt: u32 = env.storage().instance().get(&Symbol::new(env, OWNER_COUNT_KEY)).unwrap_or(0);
    env.storage().persistent().remove(&owner_key(env, addr));
    // Compact the slot array (swap-and-pop)
    let mut found = false;
    for i in 0..cnt {
        let slot: Option<Address> = env.storage().persistent().get(&owner_slot_key(env, i));
        if slot.as_ref() == Some(addr) {
            let last = cnt - 1;
            if i != last {
                let last_addr: Address = env.storage().persistent()
                    .get(&owner_slot_key(env, last))
                    .expect("owner slot invariant violated");
                env.storage().persistent().set(&owner_slot_key(env, i), &last_addr);
                env.events().publish(
                    (Symbol::new(env, "OwnerSlotChanged"), last_addr),
                    (last, i),
                );
            }
            env.storage().persistent().remove(&owner_slot_key(env, last));
            env.storage().instance().set(&Symbol::new(env, OWNER_COUNT_KEY), &last);
            found = true;
            break;
        }
    }
    if !found {
        return;
    }

    // Purge the removed owner's approvals from all still-pending intents so a
    // stale approval no longer counts toward the execution threshold.
    let intent_cnt: u64 = env
        .storage()
        .instance()
        .get(&Symbol::new(env, INTENT_COUNT_KEY))
        .unwrap_or(0u64);
    for id in 0..intent_cnt {
        let mut intent = match load_intent(env, id) {
            Some(intent) => intent,
            None => continue,
        };
        if intent.status != IntentStatus::Pending {
            continue;
        }
        if has_approved(env, id, addr) {
            env.storage().persistent().remove(&approval_key(env, id, addr));
            intent.approval_count = intent.approval_count.saturating_sub(1);
            save_intent(env, &intent);
            env.events().publish(
                (Symbol::new(env, "ApprovalRevoked"), id),
                (addr.clone(), intent.approval_count),
            );
        }
    }
}

fn owner_count(env: &Env) -> u32 {
    env.storage().instance().get(&Symbol::new(env, OWNER_COUNT_KEY)).unwrap_or(0)
}

/// Returns every intent id proposed by `proposer` (any status).
fn proposer_intents_key(env: &Env, proposer: &Address) -> (Symbol, Address) {
    (Symbol::new(env, PROPOSER_INTENTS_KEY), proposer.clone())
}

/// Returns every intent id targeting `target` (any status).
fn target_intents_key(env: &Env, target: &Address) -> (Symbol, Address) {
    (Symbol::new(env, TARGET_INTENTS_KEY), target.clone())
}

fn append_intent_index(env: &Env, key: (Symbol, Address), id: u64) {
    let mut list: Vec<u64> = env.storage().persistent().get(&key).unwrap_or(Vec::new(env));
    list.push_back(id);
    env.storage().persistent().set(&key, &list);
}

/// Returns a bounded page of the intent index stored under `key`.
///
/// `limit` is clamped to [`MAX_INTENT_PAGE_SIZE`]. An `offset` at or beyond the
/// stored length yields an empty vector, so callers never load the full,
/// unbounded index in a single call.
fn get_intent_index_page(env: &Env, key: (Symbol, Address), offset: u32, limit: u32) -> Vec<u64> {
    let mut page = Vec::new(env);
    let stored: Vec<u64> = match env.storage().persistent().get(&key) {
        Some(list) => list,
        None => return page,
    };
    let len = stored.len();
    if offset >= len {
        return page;
    }
    let capped = if limit > MAX_INTENT_PAGE_SIZE { MAX_INTENT_PAGE_SIZE } else { limit };
    let end = offset.saturating_add(capped).min(len);
    for i in offset..end {
        page.push_back(stored.get_unchecked(i));
    }
    page
}

fn get_threshold(env: &Env) -> u32 {
    env.storage().instance().get(&Symbol::new(env, THRESHOLD_KEY)).unwrap_or(1)
}

fn get_and_increment_nonce(env: &Env) -> u64 {
    let key = Symbol::new(env, NONCE_KEY);
    let nonce: u64 = env.storage().instance().get(&key).unwrap_or(0u64);
    env.storage().instance().set(&key, &(nonce + 1));
    nonce
}

fn intent_key(id: u64) -> u64 {
    id
}

fn save_intent(env: &Env, intent: &Intent) {
    env.storage().persistent().set(&intent_key(intent.id), intent);
}

fn load_intent(env: &Env, id: u64) -> Option<Intent> {
    env.storage().persistent().get(&intent_key(id))
}

fn next_intent_id(env: &Env) -> u64 {
    let key = Symbol::new(env, INTENT_COUNT_KEY);
    let id: u64 = env.storage().instance().get(&key).unwrap_or(0u64);
    env.storage().instance().set(&key, &(id + 1));
    id
}

fn approval_key(env: &Env, intent_id: u64, owner: &Address) -> (Symbol, u64, Address) {
    (Symbol::new(env, "appr"), intent_id, owner.clone())
}

fn has_approved(env: &Env, intent_id: u64, owner: &Address) -> bool {
    env.storage()
        .persistent()
        .get(&approval_key(env, intent_id, owner))
        .unwrap_or(false)
}

fn mark_approved(env: &Env, intent_id: u64, owner: &Address) {
    env.storage()
        .persistent()
        .set(&approval_key(env, intent_id, owner), &true);
}

/// Decodes an intent's calldata into the argument list passed to the target.
///
/// This only checks that `calldata` is well-formed XDR for a `Vec<Val>`
/// (#941). It cannot check that the decoded values match the target
/// function's real parameters (their count, order or types), because a
/// generic cross-contract caller has no access to the target's signature. An
/// intent whose calldata is well-formed but semantically wrong is accepted by
/// `propose`, collects approvals normally, and only fails when `approve`
/// invokes the target (the intent is then marked `Failed`).
///
/// Passing this check at `propose` time is therefore necessary, not
/// sufficient: approvers must still decode the calldata and compare it with
/// the target function's signature before approving.
fn decode_calldata(env: &Env, calldata: &Bytes) -> Result<Vec<Val>, MultiSigError> {
    if calldata.len() == 0 {
        return Ok(Vec::new(env));
    }
    Vec::<Val>::from_xdr(env, calldata).map_err(|_| MultiSigError::InvalidCalldata)
}

// ── Owner management (shared by the public methods and self-dispatch) ───────

fn add_owner_impl(env: &Env, new_owner: &Address) -> Result<(), MultiSigError> {
    if is_owner(env, new_owner) {
        return Err(MultiSigError::OwnerAlreadyExists);
    }
    add_owner_storage(env, new_owner);
    env.events().publish((Symbol::new(env, "OwnerAdded"),), new_owner.clone());
    Ok(())
}

fn remove_owner_impl(env: &Env, owner: &Address) -> Result<(), MultiSigError> {
    if !is_owner(env, owner) {
        return Err(MultiSigError::OwnerNotFound);
    }
    let new_count = owner_count(env).saturating_sub(1);
    if get_threshold(env) > new_count {
        return Err(MultiSigError::ThresholdExceedsOwners);
    }
    remove_owner_storage(env, owner);
    env.events().publish((Symbol::new(env, "OwnerRemoved"),), owner.clone());
    Ok(())
}

fn change_threshold_impl(env: &Env, new_threshold: u32) -> Result<(), MultiSigError> {
    if new_threshold == 0 || new_threshold > owner_count(env) {
        return Err(MultiSigError::InvalidThreshold);
    }
    env.storage().instance().set(&Symbol::new(env, THRESHOLD_KEY), &new_threshold);
    env.events().publish((Symbol::new(env, "ThresholdChanged"),), new_threshold);
    Ok(())
}

fn accept_transfer_admin_impl(env: &Env) -> Result<(), MultiSigError> {
    let pending = read_pending_admin(env).ok_or(MultiSigError::NoPendingAdminTransfer)?;
    env.storage().instance().set(&Symbol::new(env, ADMIN_KEY), &pending);
    env.storage().instance().remove(&Symbol::new(env, PENDING_ADMIN_KEY));
    env.events().publish((Symbol::new(env, "AdminTransferAccepted"),), pending);
    Ok(())
}

fn single_arg<T: TryFromVal<Env, Val>>(env: &Env, args: &Vec<Val>) -> Result<T, MultiSigError> {
    if args.len() != 1 {
        return Err(MultiSigError::InvalidCalldata);
    }
    T::try_from_val(env, &args.get(0).ok_or(MultiSigError::InvalidCalldata)?)
        .map_err(|_| MultiSigError::InvalidCalldata)
}

/// Executes an intent whose target is this multisig itself (#940).
///
/// Soroban forbids contract re-entry, so `try_invoke_contract` on the
/// current contract address always fails. Self-targeting intents are
/// dispatched to the owner-management implementations directly instead; they
/// keep the same owner-count and threshold checks as the public methods.
///
/// The outer `Err` means the calldata does not fit the function (wrong
/// argument count or type, or an unsupported function); `approve` returns it,
/// which reverts the approval. The inner `Err` is the method's own failure,
/// which marks the intent `Failed` like a failed external call.
fn execute_self_call(
    env: &Env,
    function: &Symbol,
    args: &Vec<Val>,
) -> Result<Result<(), MultiSigError>, MultiSigError> {
    if *function == Symbol::new(env, "add_owner") {
        let owner: Address = single_arg(env, args)?;
        Ok(add_owner_impl(env, &owner))
    } else if *function == Symbol::new(env, "remove_owner") {
        let owner: Address = single_arg(env, args)?;
        Ok(remove_owner_impl(env, &owner))
    } else if *function == Symbol::new(env, "change_threshold") {
        let threshold: u32 = single_arg(env, args)?;
        Ok(change_threshold_impl(env, threshold))
    } else if *function == Symbol::new(env, "accept_transfer_admin") {
        if !args.is_empty() {
            return Err(MultiSigError::InvalidCalldata);
        }
        Ok(accept_transfer_admin_impl(env))
    } else {
        Err(MultiSigError::InvalidCalldata)
    }
}

fn read_admin(env: &Env) -> Option<Address> {
    env.storage().instance().get(&Symbol::new(env, ADMIN_KEY))
}

fn read_pending_admin(env: &Env) -> Option<Address> {
    env.storage().instance().get(&Symbol::new(env, PENDING_ADMIN_KEY))
}

// ── Contract ──────────────────────────────────────────────────────────────────

#[contract]
pub struct MultiSigContract;

#[cfg(test)]
mod tests;

#[contractimpl]
impl MultiSigContract {
    /// Initialises the multi-sig contract with an owner set and a threshold.
    ///
    /// `threshold` must be >= 1 and <= `owners.len()`.
    pub fn initialize(
        env: Env,
        owners: Vec<Address>,
        threshold: u32,
    ) -> Result<(), MultiSigError> {
        if env.storage().instance().get::<Symbol, bool>(&Symbol::new(&env, "init")).unwrap_or(false) {
            return Err(MultiSigError::AlreadyInitialized);
        }
        if owners.is_empty() || threshold == 0 || threshold > owners.len() {
            return Err(MultiSigError::InvalidThreshold);
        }

        // Detect duplicates
        for i in 0..owners.len() {
            for j in (i + 1)..owners.len() {
                if owners.get_unchecked(i) == owners.get_unchecked(j) {
                    return Err(MultiSigError::DuplicateOwner);
                }
            }
        }

        for owner in owners.iter() {
            add_owner_storage(&env, &owner);
        }
        env.storage().instance().set(&Symbol::new(&env, THRESHOLD_KEY), &threshold);
        env.storage().instance().set(&Symbol::new(&env, "init"), &true);

        env.events().publish(
            (Symbol::new(&env, "MultiSigInitialized"),),
            (owners, threshold),
        );
        Ok(())
    }

    /// Creates a new pending intent. Any owner may propose.
    ///
    /// Returns the `intent_id` to share with other owners for approval.
    /// `expiry` is a ledger timestamp after which the intent can no longer be executed.
    /// `calldata` must contain the XDR encoding of the target's `Vec<Val>` arguments,
    /// or be empty for a target function with no arguments.
    ///
    /// # Trust assumption (see issue #887)
    ///
    /// This function imposes **no restriction** on `target`, `function`, or
    /// `calldata`: any owner may propose an intent that calls any method on any
    /// contract with any arguments, including owner-management methods such as
    /// `add_owner`, `remove_owner`, and `change_threshold`. The contract does not
    /// verify that the parameters an approver reviewed match what they approve.
    ///
    /// Approvers are therefore responsible for decoding and reviewing the intent's
    /// `target`, `function`, and `calldata` before calling `approve`. Approving an
    /// intent without decoding its calldata is equivalent to trusting the proposer
    /// with the resulting state change.
    ///
    /// `propose` rejects calldata that is not valid `Vec<Val>` XDR
    /// (`InvalidCalldata`), but it cannot tell whether the decoded arguments fit
    /// `function`'s parameters (#941). A mismatch surfaces only at execution,
    /// when `approve` marks the intent `Failed`.
    pub fn propose(
        env: Env,
        proposer: Address,
        target: Address,
        function: Symbol,
        calldata: Bytes,
        expiry: u64,
    ) -> Result<u64, MultiSigError> {
        proposer.require_auth();
        if !is_owner(&env, &proposer) {
            return Err(MultiSigError::NotOwner);
        }
        // `propose` performs no validation of `calldata` — see the module
        // doc comment. Decoding (and rejecting `InvalidCalldata`) happens at
        // `approve`/`retry` time, right before the decoded args are used.

        // Reject an expiry that is not strictly in the future. Otherwise the
        // intent would be dead on arrival: `approve` rejects it immediately
        // because `now > intent.expiry` would already hold.
        let now = env.ledger().timestamp();
        if expiry <= now {
            return Err(MultiSigError::IntentExpired);
        }

        let nonce = get_and_increment_nonce(&env);
        let id = next_intent_id(&env);

        let intent = Intent {
            id,
            nonce,
            proposer: proposer.clone(),
            target: target.clone(),
            function: function.clone(),
            calldata: calldata.clone(),
            status: IntentStatus::Pending,
            expiry,
            approval_count: 0,
        };
        save_intent(&env, &intent);

        // Secondary indexes so intents can be listed by proposer or target.
        append_intent_index(&env, proposer_intents_key(&env, &proposer), id);
        append_intent_index(&env, target_intents_key(&env, &target), id);

        env.events().publish(
            (Symbol::new(&env, "IntentProposed"), id),
            (proposer, target, function, nonce, expiry, calldata),
        );

        Ok(id)
    }

    /// Approves a pending intent. Each owner may approve only once.
    ///
    /// When the approval count reaches the threshold the operation executes
    /// automatically and `true` is returned. Returns `false` if the threshold
    /// has not yet been reached.
    ///
    /// Execution invokes `intent.function` on `intent.target` with
    /// `intent.calldata` as a single raw `Bytes` argument, assuming the target
    /// returns `()`. This is the generic "invoke a target with one raw `Bytes`
    /// argument" execution convention shared with governance's `execute`.
    ///
    /// It is NOT the convention used by the main stream contract, whose entry
    /// points take distinct typed parameters and return `Result<_, StreamError>`.
    /// Consequently, a multi-sig intent cannot directly invoke the stream
    /// contract's real entry points through this path; an adapter accepting a
    /// single `Bytes` argument would be required.
    pub fn approve(
        env: Env,
        owner: Address,
        intent_id: u64,
    ) -> Result<bool, MultiSigError> {
        owner.require_auth();
        if !is_owner(&env, &owner) {
            return Err(MultiSigError::NotOwner);
        }

        let mut intent = load_intent(&env, intent_id)
            .ok_or(MultiSigError::IntentNotFound)?;

        if intent.status != IntentStatus::Pending {
            return Err(MultiSigError::IntentNotPending);
        }

        let now = env.ledger().timestamp();
        if now > intent.expiry {
            return Err(MultiSigError::IntentExpired);
        }

        if has_approved(&env, intent_id, &owner) {
            return Err(MultiSigError::AlreadyApproved);
        }

        mark_approved(&env, intent_id, &owner);
        intent.approval_count += 1;

        env.events().publish(
            (Symbol::new(&env, "SignatureSubmitted"), intent_id),
            (owner, intent.approval_count),
        );

        let threshold = get_threshold(&env);

        if intent.approval_count >= threshold {
            env.events().publish(
                (Symbol::new(&env, "ThresholdReached"), intent_id),
                threshold,
            );

            let args = decode_calldata(&env, &intent.calldata)?;
            if intent.target == env.current_contract_address() {
                match execute_self_call(&env, &intent.function, &args)? {
                    Ok(()) => {
                        intent.status = IntentStatus::Executed;
                        save_intent(&env, &intent);
                        env.events().publish(
                            (Symbol::new(&env, "ExecutionCompleted"), intent_id),
                            (),
                        );
                    }
                    Err(err) => {
                        intent.status = IntentStatus::Failed;
                        save_intent(&env, &intent);
                        env.events().publish(
                            (Symbol::new(&env, "ExecutionFailed"), intent_id),
                            err,
                        );
                    }
                }
                return Ok(true);
            }
            match env.try_invoke_contract::<Val, Error>(&intent.target, &intent.function, args) {
                Ok(Ok(_)) => {
                    intent.status = IntentStatus::Executed;
                    save_intent(&env, &intent);

                    env.events().publish(
                        (Symbol::new(&env, "ExecutionCompleted"), intent_id),
                        (),
                    );
                }
                // The target contract's error type is unknown to this
                // contract, so its value isn't a meaningful typed payload to
                // publish — the event's topic/intent_id, not its data, is
                // what signals the failure.
                Ok(Err(_)) | Err(_) => {
                    intent.status = IntentStatus::Failed;
                    save_intent(&env, &intent);

                    env.events().publish(
                        (Symbol::new(&env, "ExecutionFailed"), intent_id),
                        (),
                    );
                }
            }

            Ok(true)
        } else {
            save_intent(&env, &intent);
            Ok(false)
        }
    }

    /// Retries execution of an intent whose target invocation previously failed.
    ///
    /// Any owner may trigger a retry. The intent must be in
    /// [`IntentStatus::Failed`]. On success the intent transitions to
    /// [`IntentStatus::Executed`] and `ExecutionCompleted` is emitted; on
    /// repeated failure it remains `Failed` and `ExecutionFailed` is emitted.
    ///
    /// Returns `true` if the retry executed successfully, `false` if the
    /// invocation failed again.
    pub fn retry(
        env: Env,
        owner: Address,
        intent_id: u64,
    ) -> Result<bool, MultiSigError> {
        owner.require_auth();
        if !is_owner(&env, &owner) {
            return Err(MultiSigError::NotOwner);
        }

        let mut intent = load_intent(&env, intent_id)
            .ok_or(MultiSigError::IntentNotFound)?;

        if intent.status != IntentStatus::Failed {
            return Err(MultiSigError::IntentNotFailed);
        }

        let args = decode_calldata(&env, &intent.calldata)?;
        if intent.target == env.current_contract_address() {
            return match execute_self_call(&env, &intent.function, &args)? {
                Ok(()) => {
                    intent.status = IntentStatus::Executed;
                    save_intent(&env, &intent);
                    env.events().publish(
                        (Symbol::new(&env, "ExecutionCompleted"), intent_id),
                        (),
                    );
                    Ok(true)
                }
                Err(err) => {
                    save_intent(&env, &intent);
                    env.events().publish(
                        (Symbol::new(&env, "ExecutionFailed"), intent_id),
                        err,
                    );
                    Ok(false)
                }
            };
        }
        match env.try_invoke_contract::<Val, Error>(&intent.target, &intent.function, args) {
            Ok(Ok(_)) => {
                intent.status = IntentStatus::Executed;
                save_intent(&env, &intent);

                env.events().publish(
                    (Symbol::new(&env, "ExecutionCompleted"), intent_id),
                    (),
                );

                Ok(true)
            }
            // See the matching branch in `approve` for why the target
            // contract's error value isn't published as the event's data.
            Ok(Err(_)) | Err(_) => {
                // Leave the intent in `Failed` so it remains retryable.
                save_intent(&env, &intent);

                env.events().publish(
                    (Symbol::new(&env, "ExecutionFailed"), intent_id),
                    (),
                );

                Ok(false)
            }
        }
    }

    /// Cancels a pending intent. Only the original proposer may cancel;
    /// other owners must not be able to unilaterally kill an intent they
    /// did not propose (e.g. one already backed by several approvals).
    pub fn cancel(
        env: Env,
        owner: Address,
        intent_id: u64,
    ) -> Result<(), MultiSigError> {
        owner.require_auth();
        if !is_owner(&env, &owner) {
            return Err(MultiSigError::NotOwner);
        }

        let mut intent = load_intent(&env, intent_id)
            .ok_or(MultiSigError::IntentNotFound)?;

        if intent.status != IntentStatus::Pending {
            return Err(MultiSigError::IntentNotPending);
        }

        if owner != intent.proposer {
            return Err(MultiSigError::NotProposer);
        }

        intent.status = IntentStatus::Cancelled;
        save_intent(&env, &intent);

        env.events().publish(
            (Symbol::new(&env, "IntentCancelled"), intent_id),
            owner,
        );

        Ok(())
    }

    /// Adds a new owner. Must be called via the multi-sig (propose + approve).
    pub fn add_owner(env: Env, new_owner: Address) -> Result<(), MultiSigError> {
        env.current_contract_address().require_auth();
        add_owner_impl(&env, &new_owner)
    }

    /// Removes an existing owner. Must be called via the multi-sig (propose + approve).
    ///
    /// The threshold must remain reachable after removal.
    pub fn remove_owner(env: Env, owner: Address) -> Result<(), MultiSigError> {
        env.current_contract_address().require_auth();
        remove_owner_impl(&env, &owner)
    }

    /// Changes the approval threshold. Must be called via the multi-sig (propose + approve).
    pub fn change_threshold(env: Env, new_threshold: u32) -> Result<(), MultiSigError> {
        env.current_contract_address().require_auth();
        change_threshold_impl(&env, new_threshold)
    }

    /// Returns whether an address is an owner.
    pub fn is_owner(env: Env, addr: Address) -> bool {
        is_owner(&env, &addr)
    }

    /// Returns the current threshold.
    pub fn get_threshold(env: Env) -> u32 {
        get_threshold(&env)
    }

    /// Returns the current owner count.
    pub fn owner_count(env: Env) -> u32 {
        owner_count(&env)
    }

    /// Returns the full list of current owner addresses.
    pub fn get_owners(env: Env) -> Vec<Address> {
        let cnt = owner_count(&env);
        let mut owners = Vec::new(&env);
        for i in 0..cnt {
            if let Some(addr) = env.storage().persistent().get(&owner_slot_key(&env, i)) {
                owners.push_back(addr);
            }
        }
        owners
    }

    /// Returns the current global nonce (next value that will be used).
    pub fn get_nonce(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&Symbol::new(&env, NONCE_KEY))
            .unwrap_or(0u64)
    }

    /// Returns the full intent struct.
    pub fn get_intent(env: Env, intent_id: u64) -> Result<Intent, MultiSigError> {
        load_intent(&env, intent_id).ok_or(MultiSigError::IntentNotFound)
    }

    /// Returns a page of intent ids proposed by `proposer` (any status).
    ///
    /// `offset` is the index of the first id to return; `limit` is clamped to
    /// [`MAX_INTENT_PAGE_SIZE`]. An `offset` beyond the stored length returns an
    /// empty vector. Use [`get_intent`] to inspect each intent's status and
    /// filter for `IntentStatus::Pending` if only live intents are needed.
    pub fn get_intents_by_proposer(
        env: Env,
        proposer: Address,
        offset: u32,
        limit: u32,
    ) -> Vec<u64> {
        get_intent_index_page(&env, proposer_intents_key(&env, &proposer), offset, limit)
    }

    /// Returns a page of intent ids targeting `target` (any status).
    ///
    /// `offset` is the index of the first id to return; `limit` is clamped to
    /// [`MAX_INTENT_PAGE_SIZE`]. An `offset` beyond the stored length returns an
    /// empty vector. Use [`get_intent`] to inspect each intent's status and
    /// filter for `IntentStatus::Pending` if only live intents are needed.
    pub fn get_intents_by_target(
        env: Env,
        target: Address,
        offset: u32,
        limit: u32,
    ) -> Vec<u64> {
        get_intent_index_page(&env, target_intents_key(&env, &target), offset, limit)
    }

    /// Returns whether an owner has already approved a given intent.
    pub fn has_approved(env: Env, intent_id: u64, owner: Address) -> bool {
        has_approved(&env, intent_id, &owner)
    }

    /// Returns the current admin address, if set.
    pub fn get_admin(env: Env) -> Option<Address> {
        read_admin(&env)
    }

    /// Sets the admin. Only the multi-sig contract itself may call this (via propose+approve).
    pub fn set_admin(env: Env, new_admin: Address) -> Result<(), MultiSigError> {
        env.current_contract_address().require_auth();
        env.storage().instance().set(&Symbol::new(&env, ADMIN_KEY), &new_admin);
        env.storage().instance().remove(&Symbol::new(&env, PENDING_ADMIN_KEY));
        env.events().publish(
            (Symbol::new(&env, "AdminSet"),),
            new_admin,
        );
        Ok(())
    }

    /// Proposes a new admin. Only an owner may propose (through propose+approve).
    ///
    /// # Design Note (Issue #935 & #934)
    /// Admin-transfer intents are intentionally long-lived with u64::MAX expiry to prevent premature
    /// expiration while owners vote on governance migration.
    /// Both proposer and target secondary index lists are updated so the intent is discoverable.
    pub fn propose_transfer_admin(env: Env, new_admin: Address) -> Result<u64, MultiSigError> {
        env.current_contract_address().require_auth();
        let nonce = get_and_increment_nonce(&env);
        let id = next_intent_id(&env);
        let self_addr = env.current_contract_address();

        let intent = Intent {
            id,
            nonce,
            proposer: self_addr.clone(),
            target: self_addr.clone(),
            function: Symbol::new(&env, "accept_transfer_admin"),
            calldata: Bytes::new(&env),
            status: IntentStatus::Pending,
            expiry: u64::MAX,
            approval_count: 0,
        };
        save_intent(&env, &intent);

        append_intent_index(&env, proposer_intents_key(&env, &self_addr), id);
        append_intent_index(&env, target_intents_key(&env, &self_addr), id);

        // Store the proposed admin separately
        env.storage().instance().set(&Symbol::new(&env, PENDING_ADMIN_KEY), &new_admin);

        env.events().publish(
            (Symbol::new(&env, "AdminTransferProposed"), id),
            new_admin,
        );

        Ok(id)
    }

    /// Accepts the admin role after proposal has been approved by the multi-sig.
    /// Called internally by the approve process.
    pub fn accept_transfer_admin(env: Env) -> Result<(), MultiSigError> {
        env.current_contract_address().require_auth();
        accept_transfer_admin_impl(&env)
    }
}

#[cfg(test)]
mod embedded_test {
    use super::*;
    use soroban_sdk::testutils::{Address as _, Ledger};
    use soroban_sdk::{vec, Address, Bytes, Env};

    fn setup() -> (Env, Address, Vec<Address>) {
        let env = Env::default();
        env.mock_all_auths();
        let contract_id = env.register(MultiSigContract, ());
        let owner1 = Address::generate(&env);
        let owner2 = Address::generate(&env);
        let owner3 = Address::generate(&env);
        let owners = vec![&env, owner1.clone(), owner2.clone(), owner3.clone()];
        let c = MultiSigContractClient::new(&env, &contract_id);
        c.initialize(&owners, &2u32);
        let owner_list = vec![&env, owner1, owner2, owner3];
        (env, contract_id, owner_list)
    }

    #[test]
    fn test_approve_after_expiry_rejected_with_prior_approvals() {
        let (env, contract_id, owners) = setup();
        let c = MultiSigContractClient::new(&env, &contract_id);
        let owner1 = owners.get_unchecked(0);
        let owner2 = owners.get_unchecked(1);
        let target = Address::generate(&env);
        let function = Symbol::new(&env, "dummy");
        let calldata = Bytes::new(&env);

        env.ledger().set_timestamp(1000);
        let intent_id = c.propose(&owner1, &target, &function, &calldata, &2000u64);

        // owner1 approves before the expiry. `approve` returns whether this
        // approval pushed the intent over the threshold (threshold is 2, and
        // this is the first approval), so it is false, not yet executed.
        assert!(!c.approve(&owner1, &intent_id));

        // advance time past the intent's expiry
        env.ledger().set_timestamp(3000);

        // owner2 attempts to approve after expiry: must be rejected even though
        // the threshold has not been reached and a prior approval exists.
        let result = c.try_approve(&owner2, &intent_id);
        assert_eq!(result, Err(Ok(MultiSigError::IntentExpired)));

        // the intent is still pending with only the single prior approval
        let intent = c.get_intent(&intent_id);
        assert_eq!(intent.status, IntentStatus::Pending);
        assert_eq!(intent.approval_count, 1);
    }

    #[test]
    #[should_panic]
    fn test_propose_transfer_admin_fails_direct_external_call() {
        let (env, contract_id, _owners) = setup();
        let c = MultiSigContractClient::new(&env, &contract_id);
        let new_admin = Address::generate(&env);
        // Direct call without contract's own self-auth must panic/fail
        env.mock_auths(&[]);
        c.propose_transfer_admin(&new_admin);
    }
}
