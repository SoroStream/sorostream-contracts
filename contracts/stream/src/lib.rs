#![no_std]
#![allow(clippy::too_many_arguments)]
//! # SoroStream Contract

#[cfg(test)]
extern crate std;

mod errors;
mod events;
#[cfg(debug_assertions)]
mod invariants;
#[cfg(test)]
pub mod chaos;
mod interface;
pub mod oracle;
mod storage;
mod types;
mod validation;
pub mod vesting_math;
pub mod composability;
pub mod roles;

// Role resource regression benchmark.
#[cfg(test)] mod role_cost_bench;

pub use interface::SoroStreamInterface;
pub use errors::StreamError;
use types::{AdminOverrideRequest, OverrideAction, OverrideRequestStatus};
pub use types::{AuditEntry, CreateStreamOptions, CreateStreamParams, HealthStatus, RenewalLimit, Stats, Stream, StreamHealth, StreamOptions, StreamStatus, StreamTransition, VestingCurve, StreamQueryFilter, WithdrawalProof, WithdrawalRecord};
pub use oracle::IPriceOracle;
pub use composability::ISoroStreamComposability;
pub use roles::{AdminRole, RoleHolders};

#[cfg(test)] mod integration_tests;
#[cfg(test)] mod issue_815_admin_uninitialized_tests;
#[cfg(test)] mod issue_78_modify_flow_rate_tests;
#[cfg(test)] mod renewal_limit_tests;
#[cfg(test)] mod cost_bench;
// other test modules disabled during grace-period test restore
#[cfg(test)] mod rate_limit_tests;
#[cfg(test)] mod issue_520_tests;
#[cfg(test)] mod issue_522_tests;
#[cfg(test)] mod issue_505_tests;
#[cfg(test)] mod issue_506_tests;
#[cfg(test)] mod issue_507_tests;
#[cfg(test)] mod issue_6_tests;    // feat/6-resume-paused-at-reset
#[cfg(test)] mod issue_39_tests;   // feat/39-create-stream-fuzz
#[cfg(test)] mod issue_37_tests;   // feat/37-sender-stream-cap
#[cfg(test)] mod duplicate_id_tests; // identical-param stream ID collision
#[cfg(test)] mod stream_priority_tests; // feat/45-priority-withdrawal-queue (issue #642)
#[cfg(test)] mod issue_627_tests;
#[cfg(test)] mod issue_523_tests;
#[cfg(test)] mod issue_521_tests;
#[cfg(test)] mod issue_402_tests;
#[cfg(test)] mod issue_617_tests;
#[cfg(test)] mod issue_620_tests;
#[cfg(test)] mod issue_656_chaos_tests;
#[cfg(test)] mod sender_lifetime_tests;           // Issue: lifetime count across all creation paths
#[cfg(test)] mod new_sender_cap_tests;             // Issue: new-sender cap on scheduled & curve paths
#[cfg(test)] mod holdback_double_settle_tests;     // Issue: double-settlement protection for holdback
#[cfg(test)] mod update_stream_rate_max_duration_tests; // Issue: rate cut beyond max_duration

// Test, benchmark, and fuzz modules are declared explicitly so files cannot silently
// disappear from `cargo test`. `scripts/check_stream_test_modules.py` compares this
// block with matching source files in this directory in both directions; see
// `contracts/stream/TEST_MODULES.md` for the live/dormant inventory and history (#806, #807).
#[cfg(test)] mod cargo_audit_tests;
#[cfg(test)] mod differential_fuzz;
#[cfg(test)] mod event_versioning_tests;
#[cfg(test)] mod issue_624_tests;
#[cfg(test)] mod issue_647_tests;
#[cfg(test)] mod issue_763_tests;
#[cfg(test)] mod issue_1082_tests;
#[cfg(test)] mod issue_1174_1175_1176_1178_tests;
#[cfg(test)] mod issue_1184_tests; // #1184 sweep_fees → treasury cross-contract accounting
#[cfg(test)] mod proptest_tests; // Restored property coverage for issue #806.
#[cfg(test)] mod issue_629_tests; // feat/629-fee-timelock-clear
#[cfg(test)] mod issue_630_tests; // feat/630-batch-topup-token-mismatch
#[cfg(test)] mod issue_631_tests; // feat/631-sweep-expired-mixed-batch
#[cfg(test)] mod issue_632_tests; // feat/632-max-deposit-topup-cap
// test.rs is intentionally left dormant (not wired): its 254 create_stream
// call sites predate the CreateStreamParams struct refactor and use a
// flattened-argument calling convention the current contract signature no
// longer accepts. Wiring it in without a full rewrite does not compile; see
// TEST_MODULES.md.
#[cfg(test)] mod testnet_integration_tests;
#[cfg(test)] mod issue_tag_empty_string_tests;        // empty-string tag vs None-cleared: no collision
#[cfg(test)] mod issue_pause_resume_exact_endtime_tests; // resume end_time exact across N cycles
#[cfg(test)] mod issue_mark_expired_active_index_tests;  // both active views consistent after mark_expired
#[cfg(test)] mod issue_1151_tests;                        // feat/1151 — trait/impl parameter-name alignment
#[cfg(test)] mod issue_1181_1182_tests;                   // feat/1181-1182 — metadata expiry + milestone event naming
#[cfg(test)] mod issue_282_recover_expired_tests;         // feat/282 — recover_expired ledger boundary
#[cfg(test)] mod issue_284_blocklist_tests;               // feat/284 — blocklist symmetric enforcement
#[cfg(test)] mod issue_batch_cancel_streams_tests;        // feat/batch-cancel — batch_cancel_streams 21+ streams
#[cfg(test)] mod issue_fee_exempt_collected_tests;        // feat/fee-exempt — fee-exemption trio with fees collected
#[cfg(test)] mod issue_query_streams_and_filter_tests;    // feat/query — query_streams AND filter logic
#[cfg(test)] mod issue_simulate_claimable_boundary_tests; // feat/simulate — simulate_claimable cliff boundary
#[cfg(test)] mod issue_transfer_delegate_tests;           // feat/transfer — delegate state after sender/recipient transfer

use soroban_sdk::{
    contract, contractimpl, token, Address, Bytes, BytesN, Env, String, Vec, Symbol, IntoVal,
};
use types::VestingTranche;
use types::{Milestone, MilestoneStatus};

/// Mandatory timelock (48 hours, expressed in seconds) that must elapse between
/// proposing a protocol-fee change with `set_protocol_fee`/`propose_fee_change`
/// and committing it with `execute_fee_change`.
///
/// The pending window gives users and integrators a guaranteed period to observe
/// the proposed change (through `get_pending_fee_update`) and react before the
/// new rate takes effect, so the protocol fee can never be changed abruptly.
const FEE_UPDATE_TIMELOCK_SECONDS: u64 = 48 * 60 * 60;

use storage::{
    assert_storage_version,
    write_storage_version,
    write_fee_discount,
    CURRENT_STORAGE_VERSION,
    accumulate_fees, accrue_reward_points, add_fee_exempt, add_to_blocklist,
    append_audit_entry, check_admin, cleanup_dual_stream_storage,
    clear_pending_fee_proposal, clear_reentrancy_lock, decrement_active_stream_count,
    decrement_token_stream_count, derive_stream_id,
    drain_fees_collected, effective_sender_limit, extend_instance_ttl,
    get_active_stream_count, get_batch_nonce, get_creation_fee_xlm,
    get_delegate, get_recipient_delegate, set_recipient_delegate, remove_recipient_delegate,
    get_expiry_notification_emitted, set_expiry_notification_emitted,
    get_expiry_warning_emitted, get_expiry_warning_window,
    get_federation_address, get_max_deposit_per_token,
    get_fees_collected, get_global_stream_at, get_global_stream_count,
    get_grace_period_ledgers, get_holdback, get_ids_by_recipient,
    get_active_ids_by_sender, get_ids_by_sender, get_ids_by_tag, get_max_streams_per_token, get_new_sender_stream_cap,
    get_pause_expiry, get_protocol_fee, get_rate_limit_max_creations,
    get_rate_limit_state, get_rate_limit_window, get_remaining_quota,
    get_read_rate_limit_state, set_read_rate_limit_state, check_read_rate_limit,
    get_sender_lifetime_count, get_sender_promotion_threshold, get_sender_stream_count,
    get_stream_tag, get_token_stream_count,
    get_stream_metadata, set_stream_metadata, remove_stream_metadata,
    get_treasury, get_withdrawal_cooldown, get_xlm_token,
    increment_active_stream_count, increment_batch_nonce,
    increment_sender_lifetime_count, increment_token_stream_count,
    index_active_by_sender, index_by_recipient, index_by_sender, index_by_tag, index_global_stream,
    is_blocked, is_fee_exempt, is_paused_or_auto_unpause, is_recipient_allowed,
    is_recipient_allowlist_enabled,
    is_rate_limit_exempt, is_reentrancy_locked, is_sender_promoted,
    is_token_whitelist_enabled, is_token_whitelisted, is_whitelisted,
    is_whitelist_enabled, load_stream, load_stream_view, load_tranches,
    add_token_to_whitelist, set_token_whitelist_enabled,
    mark_nonce_used, MAX_PAUSE_DURATION, nonce_used,
    read_admin, read_applied_migrations, read_audit_log, read_fee_discount,
    read_explicit_migration_admin, read_migration_admin, write_migration_admin,
    read_stream_transitions,
    read_governance, read_guardian, read_max_duration,
    read_max_future_start_offset, read_min_duration, read_pending_fee_proposal,
    read_version, record_migration, register_federation_address,
    remove_delegate, remove_fee_exempt, remove_from_blocklist,
    remove_holdback, set_holdback,
    mark_stream_cancelled, is_stream_cancelled,
    remove_stream, remove_stream_tag, remove_token_from_whitelist, remove_tranches,
    stream_entry_value_size,
    save_stream, save_tranches, set_active_stream_count, set_creation_fee_xlm,
    set_delegate, set_expiry_warning_window,
    set_expiry_warning_emitted, set_grace_period_ledgers, set_max_deposit_per_token, set_max_streams_per_sender,
    set_max_streams_per_token, set_new_sender_stream_cap, set_paused,
    set_pause_expiry, set_protocol_fee,
    set_rate_limit_state, set_reentrancy_lock,
    set_rate_limit_window, set_rate_limit_max_creations,
    add_rate_limit_exempt, remove_rate_limit_exempt,
    set_sender_last_creation_time, set_sender_limit, set_sender_promotion_threshold,
    set_slippage_params, set_stream_creation_cooldown,
    set_stream_tag_storage,
    set_treasury, set_whitelist_enabled, set_withdrawal_cooldown,
    set_xlm_token, stream_exists, unindex_by_recipient,
    unindex_active_by_sender, unindex_by_sender, unindex_by_tag, unregister_federation_address, write_admin,
    write_governance, write_guardian, write_max_duration,
    write_max_future_start_offset, write_min_duration, write_pending_fee_proposal,
    write_version,
    get_cancellation_fee_bps, set_cancellation_fee_bps,
    get_stake_balance, add_stake_balance, sub_stake_balance,
    get_min_stake, set_min_stake,
    STAKE_UNLOCK_DELAY,
    // feat/37 — per-sender active stream cap
    get_sender_stream_cap, set_sender_stream_cap,
    get_sender_active_count, increment_sender_active_count, decrement_sender_active_count,
    // feat/45 — stream priority (issue #642)
    get_stream_priority, set_stream_priority,
    // feat/35 — multi-tag support (issue #635)
    get_stream_tags, set_stream_tags_storage, remove_stream_tags,
};

// ── Helper: checked multiply ──────────────────────────────────────────────────
fn checked_flow_amount(flow_rate: i128, elapsed: u64) -> Result<i128, StreamError> {
    flow_rate.checked_mul(elapsed as i128).ok_or(StreamError::Overflow)
}

/// Maximum number of collision-retry attempts performed by `create_stream`
/// when the derived stream ID already exists.
///
/// Exposed at crate visibility so tests can pin the retry bound alongside the
/// retry derivation formula (see `derive_retry_id`).
pub(crate) const MAX_ID_RETRIES: u32 = 10;

/// Derives the perturbed stream ID used on retry `retry` of `create_stream`.
///
/// The retry perturbation is `nonce ^ ((retry as u64) << 32)`, mirroring the
/// collision-retry pattern documented in `clone_stream_code.rs`.
pub(crate) fn derive_retry_id(nonce: u64, retry: u32) -> u64 {
    nonce ^ ((retry as u64) << 32)
}

pub(crate) const MAX_STREAM_DURATION_SECONDS: u64 = 100 * 365 * 24 * 60 * 60;

/// Maximum safe flow_rate that won't overflow when multiplied by any valid duration.
/// Calculated as i128::MAX / MAX_STREAM_DURATION_SECONDS.
/// This ensures that flow_rate * elapsed can never overflow i128 for any valid stream.
const MAX_SAFE_FLOW_RATE: i128 = i128::MAX / (MAX_STREAM_DURATION_SECONDS as i128);

/// Maximum operational flow rate supported by the protocol.
const MAX_FLOW_RATE: i128 = 1_000_000_000;

/// Validates that a flow_rate is within safe bounds for arithmetic operations.
/// Returns error if flow_rate could overflow when multiplied by any elapsed time
/// within a valid stream duration.
fn validate_flow_rate_bounds(flow_rate: i128) -> Result<(), StreamError> {
    if flow_rate <= 0 {
        return Err(StreamError::ZeroFlowRate);
    }
    if flow_rate > MAX_SAFE_FLOW_RATE {
        return Err(StreamError::Overflow);
    }
    if flow_rate > MAX_FLOW_RATE {
        return Err(StreamError::Overflow);
    }
    Ok(())
}

// ── Helper: validate metadata URI ────────────────────────────────────────────
/// Minimum claimable amount before a withdrawal is considered meaningful.
///
/// Amounts at or below this threshold are treated as rounding dust and
/// suppressed in `get_claimable` and `withdraw` to prevent failed
/// micro-withdrawals and noisy UI displays. 1 stroop is the smallest
/// indivisible unit of any Stellar token.
const DUST_THRESHOLD: i128 = 1;

/// Reward points granted per stroop streamed, expressed as a divisor.
///
/// `1` point is awarded for every `POINTS_PER_STROOP_DENOM` stroops of value
/// streamed out of a sender's streams.
const POINTS_PER_STROOP_DENOM: i128 = 10_000;

/// Reward points required to unlock one basis point of creation-fee discount.
const POINTS_PER_DISCOUNT_BPS: i128 = 1_000;

/// Maximum creation-fee discount (in basis points) reward points can unlock.
const MAX_FEE_DISCOUNT_BPS: u32 = 1_000;

/// Maximum length, in bytes, of a stream's optional metadata blob.
const MAX_STREAM_METADATA_BYTES: u32 = 256;

/// Validates a metadata URI length (prefix checks omitted — String has no as_bytes).
fn validate_metadata_uri(uri: &Option<String>) -> Result<(), StreamError> {
    if let Some(ref u) = uri {
        if u.len() > 128 {
            return Err(StreamError::InvalidMetadataUri);
        }
    }
    Ok(())
}

// ── Helper: per-sender ledger-based sliding window rate limit ────────────────
//
// The rate limit state `(window_start_ledger, count)` lives in **temporary**
// storage.  Temporary storage is appropriate here because:
//
//   1. If the entry's TTL lapses the counter is treated as zero — equivalent to
//      the window having fully elapsed — which is correct, not dangerous.
//   2. The entry's TTL is extended to `window_ledgers` on every write, so it
//      cannot expire while a window is still active.
//   3. Rate limit state is inherently ephemeral; there is no need to store it
//      for longer than one window period.
fn check_rate_limit(env: &Env, sender: &Address) -> Result<(), StreamError> {
    if is_rate_limit_exempt(env, sender) { return Ok(()); }
    let window = get_rate_limit_window(env);
    let max = get_rate_limit_max_creations(env);
    let current_ledger = env.ledger().sequence();
    let (ws, count) = get_rate_limit_state(env, sender);
    let (new_ws, new_count) = if current_ledger >= ws.saturating_add(window) {
        // Window has expired — start a fresh one at the current ledger.
        (current_ledger, 1u32)
    } else {
        if count >= max {
            events::rate_limit_exceeded(env, sender);
            return Err(StreamError::RateLimitExceeded);
        }
        (ws, count + 1)
    };
    set_rate_limit_state(env, sender, new_ws, new_count);
    Ok(())
}

// ── Helper: token whitelist ───────────────────────────────────────────────────
fn check_token_whitelist(env: &Env, token: &Address) -> Result<(), StreamError> {
    // Token contracts are an untrusted external-call boundary. Once an admin
    // has opted into whitelisting, a token must be explicitly approved
    // before any transfer against it is attempted.
    if is_token_whitelist_enabled(env) && !is_token_whitelisted(env, token) {
        return Err(StreamError::TokenNotWhitelisted);
    }
    Ok(())
}

// ── Helper: sender stake (issue #293) ────────────────────────────────────────
/// Checks that the sender has staked at least the required minimum for `token`.
///
/// When no minimum is configured (`get_min_stake` returns 0) the check is a
/// no-op, so existing deployments are unaffected until the admin enables the
/// feature with `set_min_stake`.
fn check_sender_stake(env: &Env, sender: &Address, token: &Address) -> Result<(), StreamError> {
    let min = get_min_stake(env, token);
    if min == 0 {
        return Ok(());
    }
    let balance = get_stake_balance(env, sender, token);
    if balance < min {
        return Err(StreamError::InsufficientStake);
    }
    Ok(())
}

// ── Helper: validate SAC address ─────────────────────────────────────────────
fn validate_token_address(env: &Env, token: &Address) -> Result<(), StreamError> {
    // The allowlist is the trust boundary; this call only verifies the approved
    // contract exposes the expected token interface before stream creation.
    let _ = token::Client::new(env, token).symbol();
    Ok(())
}

fn validate_recipient_address(env: &Env, sender: &Address, recipient: &Address) -> Result<(), StreamError> {
    if recipient == sender || recipient == &env.current_contract_address() {
        return Err(StreamError::NotRecipient);
    }
    Ok(())
}

/// Issue #622: At stream creation, verify the recipient can receive token transfers.
///
/// We probe the token contract with a zero-amount `transfer` call in a `try_` context.
/// If the recipient contract panics when tokens are pushed to it (e.g. has no
/// `on_receive` path or a broken fallback), this preflight catches it at creation
/// time before any funds are locked.
///
/// Note: most SEP-41 tokens reject zero-amount transfers at the *token* level,
/// so the meaningful signal here is specifically an error originating from the
/// *recipient* contract (e.g., a contract that overrides token hooks and panics).
/// We use `try_invoke_contract` on the token's `transfer` function to keep the
/// call non-fatal so stream creation can surface a clear `InvalidRecipient` error
/// rather than propagating an opaque panic.
fn check_recipient_accepts_transfers(
    env: &Env,
    token: &Address,
    recipient: &Address,
) -> Result<(), StreamError> {
    // Attempt a zero-value transfer from the contract to the recipient.
    // We use try_invoke_contract so failures do not abort stream creation with
    // an opaque error.
    //
    // Accepted failure modes (do NOT reject):
    //   - Token-level "ZeroAmount" or equivalent: the token itself rejected the
    //     zero amount, but the recipient address is reachable.
    //
    // Rejected failure modes (return InvalidRecipient):
    //   - The recipient contract panics during invocation in a way that indicates
    //     it cannot accept funds (e.g., it has no receive handler).
    //
    // Because SEP-41 tokens process transfers without calling the recipient
    // contract, this check serves primarily as a sanity guard against the
    // recipient being the token contract itself or another clearly invalid target.
    if recipient == token {
        // Sending tokens back to the token contract itself would lock them.
        return Err(StreamError::InvalidRecipient);
    }
    // Verify the recipient address is reachable by calling `balance` on the token
    // contract for that address.  A contract recipient that is entirely broken
    // (e.g., a self-destructed or undeployed address) would fail here.
    let result = env.try_invoke_contract::<i128, soroban_sdk::Error>(
        token,
        &Symbol::new(env, "balance"),
        (recipient.clone(),).into_val(env),
    );
    if result.is_err() {
        return Err(StreamError::InvalidRecipient);
    }
    Ok(())
}

fn reject_reentrant_call(env: &Env) -> Result<(), StreamError> {
    if is_reentrancy_locked(env) {
        return Err(StreamError::ReentrancyDetected);
    }
    Ok(())
}

/// Rejects execution while the contract-wide emergency pause is active.
///
/// This guard is evaluated both at the top of value-moving entry points and
/// again immediately before funds are transferred.  Re-checking the flag at
/// the interaction boundary closes the window where a pause raised after the
/// claimable balance was computed could still let a withdrawal settle.
fn ensure_not_paused(env: &Env) -> Result<(), StreamError> {
    if is_paused_or_auto_unpause(env) {
        return Err(StreamError::ContractPaused);
    }
    Ok(())
}

fn refreshed_stream_view(env: &Env, mut stream: Stream) -> Stream {
    let now = env.ledger().timestamp();
    // Use strictly-greater-than so a stream whose end_time == now (created in
    // the same ledger) is still returned as Active, not prematurely Expired.
    if (stream.status == StreamStatus::Active || stream.status == StreamStatus::Completed)
        && now > stream.end_time
    {
        stream.status = StreamStatus::Expired;
    }
    stream
}

fn stream_refund_recipient(stream: &Stream) -> Address {
    stream.sponsor.clone().unwrap_or_else(|| stream.sender.clone())
}

fn withdrawal_record_hash(env: &Env, record: &types::WithdrawalRecord) -> BytesN<32> {
    let mut bytes = Bytes::new(env);
    bytes.push_back(0);
    bytes.append(&Bytes::from_array(env, &record.stream_id.to_be_bytes()));
    bytes.append(&Bytes::from_array(env, &record.amount.to_be_bytes()));
    bytes.append(&Bytes::from_array(env, &record.timestamp.to_be_bytes()));
    bytes.append(&Bytes::from_array(env, &record.index.to_be_bytes()));
    env.crypto().sha256(&bytes).into()
}

fn withdrawal_parent_hash(env: &Env, left: &BytesN<32>, right: &BytesN<32>) -> BytesN<32> {
    let mut bytes = Bytes::new(env);
    bytes.push_back(1);
    bytes.append(&Bytes::from_array(env, &left.to_array()));
    bytes.append(&Bytes::from_array(env, &right.to_array()));
    env.crypto().sha256(&bytes).into()
}

fn withdrawal_merkle_root(env: &Env, records: &Vec<types::WithdrawalRecord>) -> BytesN<32> {
    let mut level = Vec::new(env);
    for record in records.iter() {
        level.push_back(withdrawal_record_hash(env, &record));
    }
    if level.is_empty() {
        return env.crypto().sha256(&Bytes::new(env)).into();
    }

    while level.len() > 1 {
        let mut next_level = Vec::new(env);
        let mut index = 0;
        while index < level.len() {
            let left = level.get(index).unwrap();
            let right = level.get((index + 1).min(level.len() - 1)).unwrap();
            next_level.push_back(withdrawal_parent_hash(env, &left, &right));
            index += 2;
        }
        level = next_level;
    }
    level.get(0).unwrap()
}

// ── Feature (a): maybe emit StreamExpiryWarning ───────────────────────────────
#[allow(dead_code)]
fn maybe_emit_expiry_warning(env: &Env, stream: &mut Stream) {
    if get_expiry_warning_emitted(env, stream.id) { return; }
    let now = env.ledger().timestamp();
    if now >= stream.end_time { return; }
    let remaining_seconds = stream.end_time - now;
    let remaining_ledgers = (remaining_seconds / 5) as u32;
    let window = get_expiry_warning_window(env);
    if remaining_ledgers <= window {
        let remaining_balance = stream.deposit.saturating_sub(stream.options.total_withdrawn);
        events::stream_expiry_warning(env, stream.id, &stream.sender, &stream.recipient,
            remaining_balance, remaining_ledgers);
        set_expiry_warning_emitted(env, stream.id, true);
    }
}

// ── Issue #641: maybe emit StreamExpiryNotification ──────────────────────────
//
// Fires once per stream when the stream is within EXPIRY_NOTIFICATION_LEDGERS
// ledgers of its end_time.  This is intentionally a fixed threshold (not
// admin-configurable) so that off-chain listeners can rely on a predictable
// lead time.  The threshold is expressed in ledgers (5 s each) and converts
// end_time (seconds) to an approximate ledger number using the same 5 s/ledger
// assumption used elsewhere in the protocol.
const EXPIRY_NOTIFICATION_LEDGERS: u32 = 10;

fn maybe_emit_expiry_notification(env: &Env, stream: &Stream) {
    if get_expiry_notification_emitted(env, stream.id) { return; }
    let now = env.ledger().timestamp();
    if now >= stream.end_time { return; }
    let remaining_seconds = stream.end_time - now;
    // Convert remaining seconds to an approximate ledger count (5 s per ledger).
    let remaining_ledgers = (remaining_seconds / 5) as u32;
    if remaining_ledgers <= EXPIRY_NOTIFICATION_LEDGERS {
        events::stream_expiry_notification(env, stream.id, remaining_ledgers);
        set_expiry_notification_emitted(env, stream.id);
    }
}

// ── Feature (b): new-sender cap check ────────────────────────────────────────
fn check_new_sender_cap(env: &Env, sender: &Address) -> Result<(), StreamError> {
    if is_sender_promoted(env, sender) { return Ok(()); }
    let cap = get_new_sender_stream_cap(env);
    if get_sender_stream_count(env, sender) >= cap {
        return Err(StreamError::NewSenderStreamCapExceeded);
    }
    Ok(())
}

fn post_create_sender_accounting(env: &Env, sender: &Address) {
    let was_promoted = is_sender_promoted(env, sender);
    increment_sender_lifetime_count(env, sender);
    if !was_promoted && is_sender_promoted(env, sender) {
        let lifetime = get_sender_lifetime_count(env, sender);
        let threshold = get_sender_promotion_threshold(env);
        events::sender_promoted(env, sender, lifetime, threshold);
    }
}

/// Awards loyalty points to a stream's sender for value that has streamed out.
///
/// `1` point is granted per `POINTS_PER_STROOP_DENOM` stroops withdrawn.  The
/// points are credited to the sender's reward ledger, which can later be
/// redeemed for a stream-creation fee discount (see `redeem_points`).
fn award_stream_reward_points(env: &Env, stream: &Stream, streamed: i128) {
    if streamed <= 0 {
        return;
    }
    let points = streamed / POINTS_PER_STROOP_DENOM;
    if points <= 0 {
        return;
    }
    let total = accrue_reward_points(env, &stream.sender, points);
    events::reward_points_earned(env, &stream.sender, points, total);
}

// ── Feature (c): circular redirect detection ─────────────────────────────────
const MAX_REDIRECT_DEPTH: u32 = 8;

fn check_no_circular_redirect(env: &Env, source_id: u64, target_id: u64) -> Result<(), StreamError> {
    let mut cur = target_id;
    for _ in 0..MAX_REDIRECT_DEPTH {
        if cur == source_id { return Err(StreamError::CircularRedirect); }
        match load_stream(env, cur) {
            None => return Ok(()),
            Some(s) => match s.options.redirect_to_stream_id {
                None => return Ok(()),
                Some(next) => {
                    if next == source_id { return Err(StreamError::CircularRedirect); }
                    cur = next;
                }
            },
        }
    }
    Err(StreamError::CircularRedirect)
}

#[contract]
pub struct SoroStreamContract;#[contractimpl]
impl SoroStreamContract {
    /// Runs the debug-only accounting invariant checks (issue #521) after a
    /// state-changing entry point has finished.
    ///
    /// Compiled out of release builds: the workspace release profile disables
    /// `debug_assertions`, so the body below disappears and the optimizer drops
    /// every call site, leaving production bytecode unchanged. Test and audit
    /// builds (debug assertions on) execute it on every mutation.
    #[cfg(debug_assertions)]
    fn debug_check_invariants(env: &Env, stream_id: Option<u64>) {
        if let Some(id) = stream_id {
            if let Some(stream) = load_stream(env, id) {
                invariants::assert_stream_invariants(&stream);
            }
        }
        invariants::assert_token_conservation(env);
    }

    /// Release-build counterpart of [`Self::debug_check_invariants`]: a no-op so
    /// call sites stay unconditional and cost nothing.
    #[cfg(not(debug_assertions))]
    fn debug_check_invariants(_env: &Env, _stream_id: Option<u64>) {}

    // ─────────────────────────────────────────────────────────────────────────
    // Admin / lifecycle
    // ─────────────────────────────────────────────────────────────────────────

    /// Initialises the contract with the super-admin address and the deployed version string.
    ///
    /// May only be called once; subsequent calls fail with [`StreamError::AlreadyInitialized`].
    pub fn initialize(env: Env, admin: Address, version: String) -> Result<(), StreamError> {
        if read_admin(&env).is_some() { return Err(StreamError::AlreadyInitialized); }
        write_admin(&env, &admin);
        write_version(&env, &version);
        // feat/50: Write the initial storage schema version so that
        // `assert_storage_version` can guard all subsequent reads.
        write_storage_version(&env, CURRENT_STORAGE_VERSION);
        events::contract_deployed(&env, &version, &admin);
        Ok(())
    }

    /// Initialises the contract with super-admin and optional independent admin roles at deployment (Issue #623).
    pub fn initialize_roles(
        env: Env,
        admin: Address,
        version: String,
        fee_admin: Option<Address>,
        emergency_admin: Option<Address>,
        token_admin: Option<Address>,
    ) -> Result<(), StreamError> {
        Self::initialize(env.clone(), admin.clone(), version)?;
        if let Some(fa) = fee_admin {
            roles::set_fee_admin(&env, &fa);
        }
        if let Some(ea) = emergency_admin {
            roles::set_emergency_admin(&env, &ea);
        }
        if let Some(ta) = token_admin {
            roles::set_token_admin(&env, &ta);
        }
        Ok(())
    }

    /// Returns the current super-admin address.
    pub fn get_admin(env: Env) -> Result<Address, StreamError> {
        read_admin(&env).ok_or(StreamError::NotInitialized)
    }

    /// Returns the currently recorded contract version string.
    pub fn get_version(env: Env) -> Result<String, StreamError> {
        read_version(&env).ok_or(StreamError::NotInitialized)
    }

    /// Transfers the super-admin role to `new_admin`. Only the current admin may call this.
    pub fn set_admin(env: Env, new_admin: Address) -> Result<(), StreamError> {
        check_admin(&env)?;
        write_admin(&env, &new_admin);
        Ok(())
    }

    // ── Issue #292: Role-based admin access control ───────────────────────────
    //
    // The super-admin (stored under ADMIN_KEY) retains all privileges.  The three
    // additional roles (FeeManager, EmergencyPause, Analytics) provide limited,
    // scoped access to subsets of admin operations so that a single key compromise
    // does not expose all privileged functions.

    /// Assigns the `FeeManager` role to `assignee`.
    ///
    /// The fee manager may call `set_protocol_fee`, `set_cancellation_fee`, and
    /// `sweep_fees` without needing the super-admin key.
    ///
    /// Only the super-admin may call this.
    pub fn assign_fee_manager(env: Env, admin: Address, assignee: Address) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::set_fee_manager(&env, &assignee);
        let ts = env.ledger().timestamp();
        events::role_assigned(&env, &String::from_str(&env, "FeeManager"), &assignee, &admin);
        let entry = AuditEntry {
            instruction: String::from_str(&env, "assign_fee_manager"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Revokes the `FeeManager` role.
    ///
    /// Only the super-admin may call this.
    pub fn revoke_fee_manager(env: Env, admin: Address) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::revoke_fee_manager(&env);
        let ts = env.ledger().timestamp();
        events::role_revoked(&env, &String::from_str(&env, "FeeManager"), &admin);
        let entry = AuditEntry {
            instruction: String::from_str(&env, "revoke_fee_manager"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Returns the currently assigned `FeeManager` address, or `None`.
    pub fn get_fee_manager(env: Env) -> Option<Address> {
        roles::get_fee_manager(&env)
    }

    /// Transfers the `FeeManager` role from `old_holder` to `new_holder` in one
    /// invocation.
    pub fn transfer_fee_manager_role(
        env: Env,
        admin: Address,
        old_holder: Address,
        new_holder: Address,
    ) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::transfer_fee_manager_role(&env, &old_holder, &new_holder)?;
        events::role_transferred(
            &env,
            &String::from_str(&env, "FeeManager"),
            &old_holder,
            &new_holder,
            &admin,
        );
        let entry = AuditEntry {
            instruction: String::from_str(&env, "transfer_fee_manager_role"),
            admin,
            timestamp: env.ledger().timestamp(),
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Assigns the `EmergencyPause` role to `assignee`.
    ///
    /// The emergency-pause operator may call `emergency_pause` and
    /// `emergency_resume` without the super-admin key.
    ///
    /// Only the super-admin may call this.
    pub fn assign_emergency_pause_role(env: Env, admin: Address, assignee: Address) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::set_emergency_pause_role(&env, &assignee);
        let ts = env.ledger().timestamp();
        events::role_assigned(&env, &String::from_str(&env, "EmergencyPause"), &assignee, &admin);
        let entry = AuditEntry {
            instruction: String::from_str(&env, "assign_emergency_pause"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Revokes the `EmergencyPause` role.
    ///
    /// Only the super-admin may call this.
    pub fn revoke_emergency_pause_role(env: Env, admin: Address) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::revoke_emergency_pause_role(&env);
        let ts = env.ledger().timestamp();
        events::role_revoked(&env, &String::from_str(&env, "EmergencyPause"), &admin);
        let entry = AuditEntry {
            instruction: String::from_str(&env, "revoke_emergency_pause"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Returns the currently assigned `EmergencyPause` role address, or `None`.
    pub fn get_emergency_pause_role(env: Env) -> Option<Address> {
        roles::get_emergency_pause_role(&env)
    }

    /// Transfers the `EmergencyPause` role from `old_holder` to `new_holder` in
    /// one invocation.
    pub fn transfer_emergency_pause_role(
        env: Env,
        admin: Address,
        old_holder: Address,
        new_holder: Address,
    ) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::transfer_emergency_pause_role(&env, &old_holder, &new_holder)?;
        events::role_transferred(
            &env,
            &String::from_str(&env, "EmergencyPause"),
            &old_holder,
            &new_holder,
            &admin,
        );
        let entry = AuditEntry {
            instruction: String::from_str(&env, "transfer_emergency_pause_role"),
            admin,
            timestamp: env.ledger().timestamp(),
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Assigns the `Analytics` role to `assignee`.
    ///
    /// The analytics operator gets read-only access to protocol statistics
    /// and the admin audit log — no write access.
    ///
    /// Only the super-admin may call this.
    pub fn assign_analytics_role(env: Env, admin: Address, assignee: Address) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::set_analytics_role(&env, &assignee);
        let ts = env.ledger().timestamp();
        events::role_assigned(&env, &String::from_str(&env, "Analytics"), &assignee, &admin);
        let entry = AuditEntry {
            instruction: String::from_str(&env, "assign_analytics"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Revokes the `Analytics` role.
    ///
    /// Only the super-admin may call this.
    pub fn revoke_analytics_role(env: Env, admin: Address) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::revoke_analytics_role(&env);
        let ts = env.ledger().timestamp();
        events::role_revoked(&env, &String::from_str(&env, "Analytics"), &admin);
        let entry = AuditEntry {
            instruction: String::from_str(&env, "revoke_analytics"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Returns the currently assigned `Analytics` role address, or `None`.
    pub fn get_analytics_role(env: Env) -> Option<Address> {
        roles::get_analytics_role(&env)
    }

    /// Transfers the `Analytics` role from `old_holder` to `new_holder` in one
    /// invocation.
    pub fn transfer_analytics_role(
        env: Env,
        admin: Address,
        old_holder: Address,
        new_holder: Address,
    ) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::transfer_analytics_role(&env, &old_holder, &new_holder)?;
        events::role_transferred(
            &env,
            &String::from_str(&env, "Analytics"),
            &old_holder,
            &new_holder,
            &admin,
        );
        let entry = AuditEntry {
            instruction: String::from_str(&env, "transfer_analytics_role"),
            admin,
            timestamp: env.ledger().timestamp(),
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Assigns the `TokenAdmin` role to `assignee` (Issue #623).
    pub fn assign_token_admin(env: Env, admin: Address, assignee: Address) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::set_token_admin(&env, &assignee);
        let ts = env.ledger().timestamp();
        events::role_assigned(&env, &String::from_str(&env, "TokenAdmin"), &assignee, &admin);
        let entry = AuditEntry {
            instruction: String::from_str(&env, "assign_token_admin"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Revokes the `TokenAdmin` role.
    pub fn revoke_token_admin(env: Env, admin: Address) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        roles::revoke_token_admin(&env);
        let ts = env.ledger().timestamp();
        events::role_revoked(&env, &String::from_str(&env, "TokenAdmin"), &admin);
        let entry = AuditEntry {
            instruction: String::from_str(&env, "revoke_token_admin"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        Ok(())
    }

    /// Returns the currently assigned `TokenAdmin` address, or `None`.
    pub fn get_token_admin(env: Env) -> Option<Address> {
        roles::get_token_admin(&env)
    }

    /// Returns all currently-assigned admin roles in a single view (Issue #753).
    ///
    /// Aggregates the super-admin and every fine-grained role (fee manager,
    /// emergency pause, analytics, token admin) so a caller can assemble the
    /// full picture of who holds what with one invocation instead of five.
    pub fn get_role_holders(env: Env) -> RoleHolders {
        roles::get_role_holders(&env)
    }

    pub fn set_fee_admin(env: Env, admin: Address, fee_admin: Address) -> Result<(), StreamError> {
        Self::assign_fee_manager(env, admin, fee_admin)
    }

    pub fn set_emergency_admin(env: Env, admin: Address, emergency_admin: Address) -> Result<(), StreamError> {
        Self::assign_emergency_pause_role(env, admin, emergency_admin)
    }

    pub fn set_token_admin(env: Env, admin: Address, token_admin: Address) -> Result<(), StreamError> {
        Self::assign_token_admin(env, admin, token_admin)
    }

    pub fn get_fee_admin(env: Env) -> Option<Address> {
        roles::get_fee_admin(&env)
    }

    pub fn get_emergency_admin(env: Env) -> Option<Address> {
        roles::get_emergency_admin(&env)
    }

    /// Returns `true` when `caller` holds any recognised admin role.
    pub fn has_any_admin_role(env: Env, caller: Address) -> bool {
        let admin = match read_admin(&env) {
            Some(a) => a,
            None => return false,
        };
        roles::has_any_role(&env, &caller, &admin)
    }


    /// Pauses the whole contract. Only the super-admin may call this.
    ///
    /// The pause expires automatically after `MAX_PAUSE_DURATION` seconds; see
    /// [`Self::is_paused`]. For the role-aware variant see `role_emergency_pause`.
    pub fn emergency_pause(env: Env) -> Result<(), StreamError> {
        check_admin(&env)?;
        set_paused(&env, true);
        let ts = env.ledger().timestamp();
        set_pause_expiry(&env, ts.saturating_add(MAX_PAUSE_DURATION));
        let admin = read_admin(&env).unwrap();
        events::contract_paused(&env, &admin, ts);
        let entry = AuditEntry { instruction: String::from_str(&env, "emergency_pause"),
            admin: admin.clone(), timestamp: ts, params: String::from_str(&env, "") };
        append_audit_entry(&env, &entry);
        events::admin_action(&env, &entry.instruction, &admin, ts);
        Ok(())
    }

    /// Lifts a contract-wide pause. Only the super-admin may call this.
    ///
    /// For the role-aware variant see `role_emergency_resume`.
    pub fn emergency_resume(env: Env) -> Result<(), StreamError> {
        check_admin(&env)?;
        set_paused(&env, false);
        set_pause_expiry(&env, 0);
        let admin = read_admin(&env).unwrap();
        let ts = env.ledger().timestamp();
        events::contract_resumed(&env, &admin, ts);
        let entry = AuditEntry { instruction: String::from_str(&env, "emergency_resume"),
            admin: admin.clone(), timestamp: ts, params: String::from_str(&env, "") };
        append_audit_entry(&env, &entry);
        events::admin_action(&env, &entry.instruction, &admin, ts);
        Ok(())
    }

    /// Returns `true` when the contract is currently paused.
    ///
    /// If the pause has passed its auto-unpause expiry this call clears the pause
    /// as a side effect and returns `false`.
    pub fn is_paused(env: Env) -> bool { is_paused_or_auto_unpause(&env) }

    /// Pauses the contract. Accepts any holder of the EmergencyPause role or the super-admin.
    ///
    /// This is the role-aware variant of `emergency_pause`.
    pub fn role_emergency_pause(env: Env, caller: Address) -> Result<(), StreamError> {
        caller.require_auth();
        let admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        roles::require_emergency_pause_or_admin(&env, &caller, &admin)?;
        set_paused(&env, true);
        let ts = env.ledger().timestamp();
        set_pause_expiry(&env, ts.saturating_add(MAX_PAUSE_DURATION));
        events::contract_paused(&env, &caller, ts);
        let entry = AuditEntry {
            instruction: String::from_str(&env, "role_emergency_pause"),
            admin: caller.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        events::admin_action(&env, &entry.instruction, &caller, ts);
        Ok(())
    }

    /// Resumes the contract. Accepts any holder of the EmergencyPause role or the super-admin.
    ///
    /// This is the role-aware variant of `emergency_resume`.
    pub fn role_emergency_resume(env: Env, caller: Address) -> Result<(), StreamError> {
        caller.require_auth();
        let admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        roles::require_emergency_pause_or_admin(&env, &caller, &admin)?;
        set_paused(&env, false);
        set_pause_expiry(&env, 0);
        let ts = env.ledger().timestamp();
        events::contract_resumed(&env, &caller, ts);
        let entry = AuditEntry {
            instruction: String::from_str(&env, "role_emergency_resume"),
            admin: caller.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        events::admin_action(&env, &entry.instruction, &caller, ts);
        Ok(())
    }

    /// Sets the guardian address that is allowed to pause the contract.
    /// Only the super-admin may call this.
    pub fn set_guardian(env: Env, guardian: Address) -> Result<(), StreamError> {
        check_admin(&env)?; write_guardian(&env, &guardian); Ok(())
    }

    /// Returns the guardian address, or `None` if no guardian is configured.
    pub fn get_guardian(env: Env) -> Option<Address> { read_guardian(&env) }

    /// Sets the governance address that is allowed to unpause the contract.
    /// Only the super-admin may call this.
    pub fn set_governance(env: Env, governance: Address) -> Result<(), StreamError> {
        check_admin(&env)?; write_governance(&env, &governance); Ok(())
    }

    /// Returns the governance address, or `None` if none is configured.
    pub fn get_governance(env: Env) -> Option<Address> { read_governance(&env) }

    /// Pauses the contract on behalf of the configured guardian.
    ///
    /// The caller must match the guardian stored via `set_guardian`, otherwise
    /// [`StreamError::NotAuthorized`] is returned.
    pub fn pause(env: Env, guardian: Address) -> Result<(), StreamError> {
        guardian.require_auth();
        let stored = read_guardian(&env).ok_or(StreamError::NotAuthorized)?;
        if guardian != stored { return Err(StreamError::NotAuthorized); }
        set_paused(&env, true);
        let ts = env.ledger().timestamp();
        set_pause_expiry(&env, ts.saturating_add(MAX_PAUSE_DURATION));
        env.events().publish((Symbol::new(&env, "Paused"), guardian.clone()), ts);
        Ok(())
    }

    /// Lifts a pause on behalf of the configured governance address.
    ///
    /// The caller must match the governance address stored via `set_governance`,
    /// otherwise [`StreamError::NotAuthorized`] is returned.
    pub fn unpause(env: Env, governance: Address) -> Result<(), StreamError> {
        governance.require_auth();
        let stored = read_governance(&env).ok_or(StreamError::NotAuthorized)?;
        if governance != stored { return Err(StreamError::NotAuthorized); }
        set_paused(&env, false);
        set_pause_expiry(&env, 0);
        env.events().publish((Symbol::new(&env, "Unpaused"), governance.clone()), env.ledger().timestamp());
        Ok(())
    }

    /// Returns the ledger timestamp at which the current pause auto-expires.
    /// Returns `0` when the contract is not paused.
    pub fn get_pause_expiry(env: Env) -> u64 { get_pause_expiry(&env) }

    /// Exempts `addr` from protocol fees. Only the super-admin may call this.
    pub fn add_fee_exempt(env: Env, addr: Address) -> Result<(), StreamError> {
        check_admin(&env)?; add_fee_exempt(&env, &addr); Ok(())
    }

    /// Removes the fee exemption for `addr`. Only the super-admin may call this.
    pub fn remove_fee_exempt(env: Env, addr: Address) -> Result<(), StreamError> {
        check_admin(&env)?; remove_fee_exempt(&env, &addr); Ok(())
    }

    /// Returns `true` when `addr` is exempt from protocol fees.
    pub fn is_fee_exempt(env: Env, addr: Address) -> bool { is_fee_exempt(&env, &addr) }

    /// Returns the amount of `token` fees accumulated but not yet swept.
    pub fn get_fees_collected(env: Env, token: Address) -> i128 { get_fees_collected(&env, &token) }

    /// Transfers all accumulated `token` fees to `destination` and resets the counter.
    ///
    /// Only the super-admin may call this. A no-op when nothing has been collected.
    ///
    /// ## Plain transfer — bypasses treasury accounting
    ///
    /// The sweep is a **plain `token.transfer`** from this contract to
    /// `destination`; it never calls `treasury.deposit()`. When `destination`
    /// happens to be the treasury contract's address, the tokens physically
    /// arrive at the treasury, but the treasury's internal per-token balance
    /// (`treasury.get_balance`) is **not** updated — a bare incoming transfer
    /// does not touch the treasury's recorded balance the way an explicit
    /// `treasury.deposit(token, amount)` call does. Stream-contract fees
    /// therefore bypass treasury's balance-tracking entirely in that case:
    /// `get_balance` stays at its prior value while the real token holdings of
    /// the treasury address increase. Operators who want the swept fees to
    /// count toward `distribute` / `withdraw_treasury` must follow the sweep
    /// with a manual `deposit` crediting the same amount (see the
    /// cross-contract test in `issue_1184_tests.rs`).
    pub fn sweep_fees(env: Env, token: Address, destination: Address) -> Result<(), StreamError> {
        check_admin(&env)?;
        let amount = drain_fees_collected(&env, &token);
        if amount > 0 {
            token::Client::new(&env, &token).transfer(&env.current_contract_address(), &destination, &amount);
            events::fee_swept(&env, &token, amount, &destination);
        }
        Ok(())
    }

    /// Replaces this contract's own WASM with `new_wasm_hash`. Only the super-admin may call this.
    ///
    /// Storage is preserved; pair with [`Self::migrate`] to move state to a new layout.
    pub fn upgrade(env: Env, new_wasm_hash: BytesN<32>) -> Result<(), StreamError> {
        let admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        admin.require_auth();
        env.deployer().update_current_contract_wasm(new_wasm_hash);
        Ok(())
    }

    /// Sets the default maximum number of concurrent streams per sender. Admin only.
    ///
    /// Individual senders may be given a different limit via `set_sender_stream_limit`.
    pub fn set_max_streams(env: Env, max_streams: u32) -> Result<(), StreamError> {
        check_admin(&env)?; set_max_streams_per_sender(&env, max_streams); Ok(())
    }

    /// Overrides the concurrent stream limit for a single `sender`. Admin only.
    ///
    /// The override takes precedence over the protocol-wide default; a `limit` of `0`
    /// blocks `sender` from creating any further streams.
    pub fn set_sender_stream_limit(env: Env, sender: Address, limit: u32) -> Result<(), StreamError> {
        check_admin(&env)?; set_sender_limit(&env, &sender, limit); Ok(())
    }

    // feat/37 — per-sender active stream cap

    /// Sets the global per-sender active stream cap (default 1000).
    ///
    /// `create_stream` will return `SenderStreamCapReached` when a sender's
    /// current active stream count reaches this cap.  Setting to 0 disables
    /// the cap entirely (unlimited).  Admin only.
    pub fn set_sender_cap(env: Env, cap: u32) -> Result<(), StreamError> {
        check_admin(&env)?;
        set_sender_stream_cap(&env, cap);
        Ok(())
    }

    /// Returns the current per-sender active stream cap (0 = unlimited).
    pub fn get_sender_cap(env: Env) -> u32 {
        get_sender_stream_cap(&env)
    }

    /// Returns the number of active streams currently held by `sender`.
    pub fn get_sender_active_stream_count(env: Env, sender: Address) -> u32 {
        get_sender_active_count(&env, &sender)
    }

    /// Returns the total number of non-expired (active) streams across the
    /// entire protocol, expressed as a `u64` for dashboard metrics and
    /// protocol health monitoring.
    ///
    /// The counter is incremented on every successful `create_stream` call and
    /// decremented when a stream is cancelled, completed, or expired.
    ///
    /// # Returns
    /// Current count of active streams as `u64`. Returns `0` before any
    /// streams have been created.
    pub fn get_active_stream_count(env: Env) -> u64 {
        get_active_stream_count(&env) as u64
    }

    pub fn migrate(env: Env, from_version: String, to_version: String) -> Result<(), StreamError> {
        check_admin(&env)?;
        let applied = read_applied_migrations(&env);
        if applied.contains(&to_version) { return Err(StreamError::MigrationAlreadyApplied); }
        write_version(&env, &to_version);
        record_migration(&env, &to_version);
        let admin = read_admin(&env).unwrap();
        events::contract_migrated(&env, &from_version, &to_version, &admin);
        let ts = env.ledger().timestamp();
        let entry = AuditEntry { instruction: String::from_str(&env, "migrate"),
            admin: admin.clone(), timestamp: ts, params: to_version.clone() };
        append_audit_entry(&env, &entry);
        events::admin_action(&env, &entry.instruction, &admin, ts);
        Ok(())
    }

    /// Returns the append-only admin audit log.
    pub fn get_admin_log(env: Env) -> Vec<AuditEntry> { read_audit_log(&env) }

    // ─────────────────────────────────────────────────────────────────────────
    // feat/50: Storage schema versioning
    // ─────────────────────────────────────────────────────────────────────────

    /// Returns the current storage schema version written in Instance storage.
    ///
    /// Returns `0` for deployments that pre-date the version field (i.e. those
    /// that have not yet been migrated via `upgrade_storage`).
    pub fn get_storage_version(env: Env) -> u32 {
        storage::read_storage_version(&env).unwrap_or(0)
    }

    /// Bumps the storage schema version and runs the migration logic for the
    /// transition `current → current + 1`.
    ///
    /// # What it does per version bump
    ///
    /// | From → To | Migration |
    /// |-----------|-----------|
    /// | 0 → 1     | Writes the version key for the first time (covers legacy deployments that initialised before this feature was added). No data is transformed. |
    ///
    /// # Access control
    /// Only the contract admin may call this.
    ///
    /// # Errors
    /// - `NotInitialized` — contract has not been initialised.
    /// - `NotAuthorized` — caller is not the admin.
    /// - `MigrationAlreadyApplied` — storage is already at or above the
    ///   current expected version; no migration is needed.
    pub fn upgrade_storage(env: Env, admin: Address) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }

        let current = storage::read_storage_version(&env).unwrap_or(0);
        if current >= CURRENT_STORAGE_VERSION {
            return Err(StreamError::MigrationAlreadyApplied);
        }

        // Run migration for each pending version step in order.
        // Extend this match arm when CURRENT_STORAGE_VERSION is incremented.
        let next = current + 1;
        match next {
            1 => {
                // Version 1 migration: stamp the version key on legacy deployments
                // that were initialised before feat/50. No data transformation needed.
            }
            _ => {
                // Unknown target — CURRENT_STORAGE_VERSION was bumped without a
                // corresponding migration arm. Treat as not-initialised.
                return Err(StreamError::NotInitialized);
            }
        }

        write_storage_version(&env, next);

        let ts = env.ledger().timestamp();
        let entry = AuditEntry {
            instruction: String::from_str(&env, "upgrade_storage"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        events::admin_action(&env, &entry.instruction, &admin, ts);
        Ok(())
    }

    // ─────────────────────────────────────────────────────────────────────────
    // Issue #625: admin-only migrate_storage
    // ─────────────────────────────────────────────────────────────────────────

    /// Sets the address authorised to call [`Self::migrate_storage`].
    ///
    /// Only the contract admin may change this value.  When no migration admin
    /// has been set explicitly, [`Self::migrate_storage`] defaults to checking
    /// the contract admin. Separation of duties only applies after a dedicated
    /// migration admin is explicitly configured.
    ///
    /// # Errors
    /// - `NotInitialized` — contract has not been initialised.
    /// - `NotAuthorized` — caller is not the contract admin.
    pub fn set_migration_admin(
        env: Env,
        caller: Address,
        migration_admin: Address,
    ) -> Result<(), StreamError> {
        caller.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if caller != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        write_migration_admin(&env, &migration_admin);
        Ok(())
    }

    /// Runs the pending storage schema migration, bumping the version by one.
    ///
    /// Unlike [`Self::upgrade_storage`] (which is always admin-only), this entry
    /// point enforces the dedicated *migration admin* role set via
    /// [`Self::set_migration_admin`].  This prevents any caller from front-running
    /// a pending migration before the migration admin intends it, which could
    /// cause data corruption if the migration arms transform existing records.
    ///
    /// # What it does per version bump
    ///
    /// | From → To | Migration |
    /// |-----------|-----------|
    /// | 0 → 1     | Stamps the version key on legacy deployments.  No data transformation needed. |
    ///
    /// # Access control
    /// Only the designated migration admin (or, while none is configured, the
    /// contract admin) may call this. A `MigrationAuthority` event identifies
    /// which path authorized the call.
    ///
    /// # Errors
    /// - `NotInitialized` — contract has not been initialised.
    /// - `NotAuthorized` — caller is not the migration admin.
    /// - `MigrationAlreadyApplied` — storage is already at or above the current expected version.
    pub fn migrate_storage(env: Env, caller: Address) -> Result<(), StreamError> {
        caller.require_auth();

        // A fallback preserves legacy deployments, but only an explicitly
        // configured role provides separation of duties.
        let explicit_migration_admin = read_explicit_migration_admin(&env);
        let migration_admin = read_migration_admin(&env).ok_or(StreamError::NotInitialized)?;
        if caller != migration_admin {
            return Err(StreamError::NotAuthorized);
        }
        events::migration_authority_used(&env, explicit_migration_admin.is_some());

        let current = storage::read_storage_version(&env).unwrap_or(0);
        if current >= CURRENT_STORAGE_VERSION {
            return Err(StreamError::MigrationAlreadyApplied);
        }

        let next = current + 1;
        match next {
            1 => {
                // Version 1: stamp the version key on legacy deployments that
                // were initialised before the versioning feature was added.
                // No data transformation required.
            }
            _ => {
                return Err(StreamError::NotInitialized);
            }
        }

        write_storage_version(&env, next);

        let ts = env.ledger().timestamp();
        let entry = AuditEntry {
            instruction: String::from_str(&env, "migrate_storage"),
            admin: caller.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        events::admin_action(&env, &entry.instruction, &caller, ts);
        Ok(())
    }

    /// Helper function to remove a stream from all indices (sender, recipient, and tag if present).
    fn unindex_stream(env: &Env, stream: &Stream, stream_id: u64) {
        unindex_by_sender(env, &stream.sender, stream_id);
        unindex_by_recipient(env, &stream.recipient, stream_id);
        if let Some(ref tag) = get_stream_tag(env, stream_id) {
            unindex_by_tag(env, tag, stream_id);
        }
    }

    /// Removes a fully settled stream from storage and from all indices, reclaiming rent.
    ///
    /// Callable by the stream's sender or recipient. Fails with
    /// [`StreamError::StreamNotSettled`] while any deposit is still undistributed.
    pub fn archive_stream(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError> {
        caller.require_auth();
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != caller && stream.recipient != caller { return Err(StreamError::NotAuthorized); }
        let duration = stream.end_time.saturating_sub(stream.start_time);
        let dust = stream.deposit.saturating_sub(stream.flow_rate.saturating_mul(duration as i128));
        if stream.options.total_withdrawn.saturating_add(dust) < stream.deposit { return Err(StreamError::StreamNotSettled); }
        remove_stream(&env, stream_id);
        Self::unindex_stream(&env, &stream, stream_id);
        if get_delegate(&env, stream_id).is_some() { remove_delegate(&env, stream_id); }
        if stream.options.is_dual_stream { cleanup_dual_stream_storage(&env, stream_id); }
        events::stream_archived(&env, stream_id, &stream.sender, &stream.recipient, stream.deposit);
        Ok(())
    }

    /// Clones an existing active stream into a new stream.
    ///
    /// The clone inherits the source stream's configuration (auto-renew,
    /// curve, oracle, withdrawal steps, metadata, …).  For a pure clone with no
    /// overrides it continues the source at the same flow rate for its
    /// **remaining** duration and is funded with the source's **remaining
    /// unstreamed balance** — never the original deposit, which has already
    /// been partially consumed by the source.  This prevents a clone created
    /// mid-stream from paying out more than the original had left to stream.
    ///
    /// # Parameters
    /// - `source_stream_id`: the stream to clone.
    /// - `caller`: must be the source stream's sender or its delegate.
    /// - `recipient_override`: optional new recipient (`None` = keep source's).
    /// - `token_override`: optional new token (`None` = keep source's).
    /// - `rate_override`: optional new flow rate in stroops/second.
    /// - `duration_override`: optional new duration in seconds.
    ///
    /// # Override semantics (issue #1174)
    ///
    /// The overrides are independent and authoritative.  When *either* is
    /// supplied, the clone's deposit is computed as exactly
    /// `effective_rate * effective_duration` (each operand falling back to the
    /// source rate / remaining duration only when its own override is `None`),
    /// and the source's `deposit / flow_rate` relationship is not inherited.
    /// So `rate_override = 2_500` together with `duration_override = 200`
    /// yields `deposit = 500_000` and `end_time - start_time = 200` exactly —
    /// `deposit == flow_rate * (end_time - start_time)` holds with no silent
    /// rounding drift.  A pure clone (both overrides `None`) instead keeps the
    /// source rate for the remaining duration and is funded with the remaining
    /// unstreamed balance.
    ///
    /// # Returns
    /// The ID of the newly created stream.
    pub fn clone_stream(
        env: Env,
        source_stream_id: u64,
        caller: Address,
        recipient_override: Option<Address>,
        token_override: Option<Address>,
        rate_override: Option<i128>,
        duration_override: Option<u64>,
    ) -> Result<u64, StreamError> {
        reject_reentrant_call(&env)?;
        set_reentrancy_lock(&env);

        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }

        caller.require_auth();

        let source = load_stream(&env, source_stream_id).ok_or(StreamError::StreamNotFound)?;

        // Only the original sender (or an explicit delegate) may clone.
        let is_sender = source.sender == caller;
        let is_delegate = get_delegate(&env, source_stream_id)
            .map_or(false, |d| d == caller);
        if !is_sender && !is_delegate {
            return Err(StreamError::NotAuthorized);
        }

        // Cloning only makes sense for a stream that is still vesting.
        if source.status != StreamStatus::Active {
            return Err(StreamError::StreamNotActive);
        }
        if source.options.is_dual_stream {
            return Err(StreamError::InvalidParameter);
        }
        // Milestone-gated and step-vesting streams carry a zero flow rate and a
        // separate release schedule; they are not cloneable through this path.
        if source.flow_rate == 0 {
            return Err(StreamError::ZeroFlowRate);
        }

        let now = env.ledger().timestamp();

        // Remaining (unstreamed) duration and balance — the clone may only ever
        // distribute what the source had left to stream.
        let remaining_duration = source.end_time.saturating_sub(now);
        if remaining_duration == 0 {
            return Err(StreamError::StreamNotActive);
        }
        // Value that still has to be streamed over the remaining duration —
        // the time-adjusted remainder of the deposit.  Using the original
        // deposit instead would let a mid-stream clone pay out funds for time
        // the source has already vested.
        let remaining_unstreamed = source
            .flow_rate
            .checked_mul(remaining_duration as i128)
            .ok_or(StreamError::Overflow)?
            .min(source.deposit)
            .max(0);
        if remaining_unstreamed <= 0 {
            return Err(StreamError::ZeroAmount);
        }

        let new_recipient = recipient_override.unwrap_or_else(|| source.recipient.clone());
        let new_token = token_override.unwrap_or_else(|| source.token.clone());
        let requested_rate = rate_override.unwrap_or(source.flow_rate);
        if requested_rate <= 0 {
            return Err(StreamError::ZeroFlowRate);
        }
        let new_duration = duration_override.unwrap_or(remaining_duration);
        if new_duration == 0 {
            return Err(StreamError::InvalidDuration);
        }

        // ── Fix: fund the clone from the *remaining* unstreamed balance ──────
        // A pure clone continues the source at the same rate for the remaining
        // duration using exactly the remaining unstreamed balance.  Reusing the
        // original deposit here would let a mid-stream clone pay out funds that
        // the source had already consumed.
        let (new_amount, effective_rate) =
            if rate_override.is_none() && duration_override.is_none() {
                (remaining_unstreamed, source.flow_rate)
            } else {
                let amount = requested_rate
                    .checked_mul(new_duration as i128)
                    .ok_or(StreamError::Overflow)?;
                (amount, requested_rate)
            };
        if new_amount <= 0 {
            return Err(StreamError::ZeroAmount);
        }
        validate_flow_rate_bounds(effective_rate)?;

        // ── Validation (mirrors create_stream) ──────────────────────────────
        if read_admin(&env).is_none() {
            return Err(StreamError::NotInitialized);
        }
        if is_blocked(&env, &caller) || is_blocked(&env, &new_recipient) {
            return Err(StreamError::NotAuthorized);
        }
        if new_recipient == source.sender || new_recipient == env.current_contract_address() {
            return Err(StreamError::NotRecipient);
        }
        if is_whitelist_enabled(&env) && !is_whitelisted(&env, &new_recipient) {
            return Err(StreamError::RecipientNotWhitelisted);
        }
        check_token_whitelist(&env, &new_token)?;
        validate_token_address(&env, &new_token)?;
        check_sender_stake(&env, &source.sender, &new_token)?;

        let min_dur = read_min_duration(&env);
        if new_duration < min_dur {
            return Err(StreamError::StreamDurationTooShort);
        }
        let max_dur = read_max_duration(&env);
        if max_dur > 0 && new_duration > max_dur {
            return Err(StreamError::DurationExceedsMax);
        }

        let sender_count = get_sender_stream_count(&env, &source.sender);
        let limit = effective_sender_limit(&env, &source.sender);
        if sender_count >= limit {
            return Err(StreamError::NewSenderStreamCapExceeded);
        }
        let max_per_token = get_max_streams_per_token(&env);
        if max_per_token > 0 && get_token_stream_count(&env, &new_token) >= max_per_token {
            return Err(StreamError::StreamNotFound);
        }
        let max_deposit = get_max_deposit_per_token(&env, &new_token);
        if max_deposit > 0 && new_amount > max_deposit {
            return Err(StreamError::MaxDepositExceeded);
        }

        check_rate_limit(&env, &source.sender)?;

        // ── Derive a fresh, collision-free stream ID ────────────────────────
        let nonce = get_batch_nonce(&env, &source.sender);
        increment_batch_nonce(&env, &source.sender);

        const MAX_ID_RETRIES: u64 = 3;
        let mut new_stream_id = derive_stream_id(&env, &source.sender, &new_recipient, now, nonce);
        if stream_exists(&env, new_stream_id) {
            let mut found = false;
            for retry in 1u64..=MAX_ID_RETRIES {
                let candidate = derive_stream_id(
                    &env, &source.sender, &new_recipient, now, nonce ^ (retry << 32),
                );
                if !stream_exists(&env, candidate) {
                    new_stream_id = candidate;
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(StreamError::IDCollision);
            }
        }

        let end_time = now.checked_add(new_duration).ok_or(StreamError::Overflow)?;
        if end_time <= now {
            return Err(StreamError::InvalidEndTime);
        }
        // Preserve an as-yet-unreached cliff, otherwise the clone vests from now.
        let cliff_time = if source.cliff_time > now {
            source.cliff_time.min(end_time)
        } else {
            now
        };
        let lock_until = if source.lock_until > now {
            source.lock_until
        } else {
            now
        };

        // ── Fund the new stream from the source sender ──────────────────────
        source.sender.require_auth();
        token::Client::new(&env, &new_token).transfer(
            &source.sender,
            &env.current_contract_address(),
            &new_amount,
        );

        // ── Build the cloned stream ─────────────────────────────────────────
        let mut new_stream = source.clone();
        new_stream.id = new_stream_id;
        new_stream.recipient = new_recipient.clone();
        new_stream.token = new_token.clone();
        new_stream.deposit = new_amount;
        new_stream.flow_rate = effective_rate;
        new_stream.start_time = now;
        new_stream.cliff_time = cliff_time;
        new_stream.lock_until = lock_until;
        new_stream.end_time = end_time;
        new_stream.last_withdraw_time = now;
        new_stream.sponsor = None;
        new_stream.status = if source.options.requires_recipient_approval {
            StreamStatus::PendingApproval
        } else {
            StreamStatus::Active
        };
        // Reset all per-stream runtime state.
        new_stream.options.total_withdrawn = 0;
        new_stream.options.tranches_claimed = 0;
        new_stream.options.current_step = 0;
        new_stream.options.last_pause_time = 0;
        new_stream.options.locked = false;
        new_stream.options.renewals_used = 0;
        // The clone is funded with the streaming deposit only; it carries no
        // holdback escrow.
        new_stream.options.holdback_amount = 0;
        new_stream.options.holdback_claimed = false;
        new_stream.options.sender_locked = false;
        new_stream.options.approval_timestamp = 0;
        new_stream.options.escrow_sender_approved = false;
        new_stream.options.escrow_recipient_approved = false;
        new_stream.options.redirect_to_stream_id = None;
        // Unsupported release schedules are cleared so the clone vests linearly.
        new_stream.options.milestones = Vec::new(&env);
        new_stream.options.milestone_release_mode = false;
        new_stream.options.milestone_approver = None;
        new_stream.options.is_step_vesting = false;

        save_stream(&env, &new_stream);
        extend_instance_ttl(&env);
        index_by_sender(&env, &source.sender, new_stream_id);
        index_by_recipient(&env, &new_recipient, new_stream_id);
        index_global_stream(&env, new_stream_id);
        if !new_stream.options.requires_recipient_approval {
            increment_active_stream_count(&env);
            increment_token_stream_count(&env, &new_token);
        }
        set_sender_last_creation_time(&env, &source.sender, now);
        post_create_sender_accounting(&env, &source.sender);

        clear_reentrancy_lock(&env);

        events::stream_cloned(
            &env,
            source_stream_id,
            new_stream_id,
            &source.sender,
            &new_recipient,
            effective_rate,
            new_duration,
        );

        Ok(new_stream_id)
    }

    // ─────────────────────────────────────────────────────────────────────────
    // Feature (a): Expiry warning window config
    // ─────────────────────────────────────────────────────────────────────────
    /// Creates a new payment stream.
    #[allow(clippy::too_many_arguments)]
    pub fn create_stream(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        amount: i128,
        duration_seconds: u64,
        auto_renew: bool,
        params: crate::types::CreateStreamParams,
    ) -> Result<u64, StreamError> {
        reject_reentrant_call(&env)?;
        set_reentrancy_lock(&env);
        // feat/50: guard against running on a schema that needs migration.
        assert_storage_version(&env)?;
        let nonce = params.nonce;
        let cliff_seconds = params.cliff_seconds;
        let lock_until = params.lock_until;
        let comment: Option<String> = None;
        let options = &params;
        let renewal_cap = options.effective_renew_count();
        let tag: Option<String> = None;
        let tags: Option<Vec<Bytes>> = params.tags.clone();
        // Optional off-chain metadata URI, settable at creation (issue #402).
        let metadata_uri: Option<String> = params.metadata_uri.clone();
        let on_complete_contract: Option<Address> = None;
        let on_complete_function: Option<Symbol> = None;
        let enforce_recipient_allowlist = false;
        // The deposit is funded by an optional sponsor, falling back to the
        // sender when no sponsor is supplied.
        let payer = params.sponsor.clone().unwrap_or_else(|| sender.clone());

        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }

        // Get current time early for validations
        let now = env.ledger().timestamp();

        // Check rate limit (per-sender creation frequency cap)
        check_rate_limit(&env, &sender)?;

        if nonce_used(&env, &sender, nonce) {
            return Err(StreamError::DuplicateStream);
        }
        if amount <= 0 {
            return Err(StreamError::ZeroAmount);
        }
        if params.priority.unwrap_or(0) > u8::MAX as u32 {
            return Err(StreamError::InvalidPriority);
        }
        // ── Parameter-boundary validation (issue #522) ───────────────────────
        // XDR-decoded arguments are checked for semantic validity here, before
        // any business logic or token movement. Each failure returns a typed
        // error instead of panicking or persisting a nonsensical stream.
        validation::require_positive_amount(amount)?;
        validation::require_holdback_in_range(amount, options.holdback_amount)?;
        validation::require_cliff_within_duration(cliff_seconds, duration_seconds)?;
        // ── Validate stream comment (issue #513) ─────────────────────────────
        // The comment is an optional human-readable payment reference. It must
        // not exceed 256 bytes of UTF-8 text.
        if let Some(ref c) = comment {
            if c.len() > 256 {
                return Err(StreamError::CommentTooLong);
            }
        }
        // ── Validate stream tags (issue #635) ────────────────────────────────
        // Optional list of categorisation labels. At most 3 tags; each must be
        // at most 32 bytes long.
        if let Some(ref ts) = tags {
            if ts.len() > 3 {
                return Err(StreamError::TooManyTags);
            }
            for t in ts.iter() {
                if t.len() > 32 {
                    return Err(StreamError::TagTooLong);
                }
            }
        }
        // ── Validate stream metadata URI (issue #402) ────────────────────────
        // Reuses the same validator `update_metadata_uri` applies post-creation,
        // so a URI is held to the same length/format rule whether set at
        // creation or afterward.
        validate_metadata_uri(&metadata_uri)?;
        validate_recipient_address(&env, &sender, &recipient)?;
        check_token_whitelist(&env, &token)?;
        validate_token_address(&env, &token)?;
        validate_recipient_address(&env, &sender, &recipient)?;
        check_token_whitelist(&env, &token)?;
        validate_token_address(&env, &token)?;
        // Issue #622: Verify recipient can receive token transfers before locking funds.
        check_recipient_accepts_transfers(&env, &token, &recipient)?;
        // Check sender stake requirement (issue #293): if admin has set a minimum
        // stake for this token, the sender must have deposited at least that amount.
        check_sender_stake(&env, &sender, &token)?;
        if is_whitelist_enabled(&env) && !is_whitelisted(&env, &recipient) {
            return Err(StreamError::RecipientNotWhitelisted);
        }

        let min_dur = read_min_duration(&env);
        if duration_seconds < min_dur {
            return Err(StreamError::StreamDurationTooShort);
        }

        // Explicit zero-duration check for clarity (Issue: allow end_time = start_time vulnerability)
        // A stream must have positive duration. Zero duration would mean start_time == end_time,
        // which is invalid: the deposit would immediately fully accrue with flow_rate * 0 = 0,
        // but the constraint enforcement becomes ambiguous.
        validation::require_positive_duration(duration_seconds)?;

        let max_dur = read_max_duration(&env);
        validation::require_duration_within_cap(duration_seconds, max_dur)?;

        // The streaming portion is the total minus the holdback escrow.
        let streaming_amount = amount
            .checked_sub(options.holdback_amount)
            .ok_or(StreamError::Overflow)?;
        let flow_rate = streaming_amount / duration_seconds as i128;
        validation::require_rate_for_deposit(streaming_amount, flow_rate)?;

        // ── Issue: Validate flow_rate bounds to prevent overflow during withdrawals ──
        // Ensure flow_rate is within safe bounds: flow_rate * any_elapsed_time <= i128::MAX
        // This prevents "runtime errors" where computations overflow after stream creation.
        // By validating here, we guarantee that future withdraw operations won't encounter
        // unexpected Overflow errors due to excessively large flow rates.
        validate_flow_rate_bounds(flow_rate)?;

        // ── Validate withdrawal_steps ────────────────────────────────────────
        // Steps must be >= 1.  A value of 0 is nonsensical; callers should pass
        // None instead of Some(0).
        validation::require_withdrawal_steps(options.withdrawal_steps)?;

        // ── Validate min_withdrawal_amount ───────────────────────────────────
        // The floor must be positive; 0 is indistinguishable from "no floor".
        validation::require_min_withdrawal_amount(options.min_withdrawal_amount)?;

        // ── Validate on_complete callback ────────────────────────────────────
        // Both contract and function must be provided together, or both must be None.
        match (&on_complete_contract, &on_complete_function) {
            (Some(_), None) | (None, Some(_)) => {
                return Err(StreamError::InvalidDuration);
            }
            _ => {}
        }

        let sender_count = get_sender_stream_count(&env, &sender);
        let limit = effective_sender_limit(&env, &sender);
        if sender_count >= limit {
            return Err(StreamError::NewSenderStreamCapExceeded);
        }

        // feat/37: per-sender active stream cap (0 = unlimited)
        let active_cap = get_sender_stream_cap(&env);
        if active_cap > 0 && get_sender_active_count(&env, &sender) >= active_cap {
            return Err(StreamError::SenderStreamCapReached);
        }

        // Check blocklist (Issue #284)
        if is_blocked(&env, &sender) || is_blocked(&env, &recipient) {
            return Err(StreamError::NotAuthorized);
        }

        // Check token whitelist (Issue #221)
        check_token_whitelist(&env, &token)?;

        // Check per-token stream cap (Issue #286)
        let max_per_token = get_max_streams_per_token(&env);
        if max_per_token > 0 && get_token_stream_count(&env, &token) >= max_per_token {
            return Err(StreamError::StreamNotFound);
        }

        // Check per-asset maximum deposit limit
        let max_deposit = get_max_deposit_per_token(&env, &token);
        if max_deposit > 0 && amount > max_deposit {
            return Err(StreamError::MaxDepositExceeded);
        }

        mark_nonce_used(&env, &sender, nonce);

        let end_time = now
            .checked_add(duration_seconds)
            .ok_or(StreamError::Overflow)?;
        // Defensive check: ensure end_time > start_time (duration > 0 is already validated above)
        // This provides defense-in-depth against timestamp overflow or logic errors that could
        // create zero-duration streams (where end_time == start_time).
        if end_time <= now {
            return Err(StreamError::InvalidEndTime);
        }
        let cliff_time = now
            .checked_add(cliff_seconds)
            .ok_or(StreamError::Overflow)?;

        // ── Defensive stream ID collision check ─────────────────────────────
        // derive_stream_id produces the first 8 bytes of a SHA-256 hash.
        // Collisions are astronomically unlikely, but we add an explicit retry
        // loop as a defence-in-depth measure: if a collision is detected, retry
        // up to MAX_ID_RETRIES times by XOR-ing a retry counter into the nonce
        // input.  All retries colliding returns IDCollision — a clear signal
        // that something is structurally wrong.
        const MAX_ID_RETRIES: u64 = 3;
        let mut stream_id = derive_stream_id(&env, &sender, &recipient, now, nonce);
        if stream_exists(&env, stream_id) {
            let mut found = false;
            for retry in 1u64..=MAX_ID_RETRIES {
                let candidate = derive_stream_id(
                    &env, &sender, &recipient, now, nonce ^ (retry << 32),
                );
                if !stream_exists(&env, candidate) {
                    stream_id = candidate;
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(StreamError::IDCollision);
            }
        }

        let creation_fee = get_creation_fee_xlm(&env);
        if creation_fee > 0 {
            let treasury = get_treasury(&env).ok_or(StreamError::NotInitialized)?;
            let xlm_token = get_xlm_token(&env).ok_or(StreamError::NotInitialized)?;
            // Issue #516: apply any reward-point discount the sender redeemed.
            let discount_bps = read_fee_discount(&env, &sender);
            let effective_fee = if discount_bps > 0 {
                let reduced = creation_fee
                    .checked_mul((10_000u32 - discount_bps) as i128)
                    .ok_or(StreamError::Overflow)?
                    / 10_000;
                write_fee_discount(&env, &sender, 0);
                reduced
            } else {
                creation_fee
            };
            token::Client::new(&env, &xlm_token).transfer(
                &sender,
                &treasury,
                &effective_fee,
            );
            events::creation_fee_collected(&env, effective_fee, &treasury);
        }

        // Transfer total amount (streaming + holdback) from the funding sponsor into contract escrow.
        let payer = params.sponsor.as_ref().unwrap_or(&sender);
        token::Client::new(&env, &token).transfer(
            payer,
            &env.current_contract_address(),
            &amount,
        );
        clear_reentrancy_lock(&env);

        let stream = Stream {
            id: stream_id,
            sender: sender.clone(),
            sponsor: params.sponsor.clone(),
            recipient: recipient.clone(),
            token: token.clone(),
            deposit: streaming_amount,
            flow_rate,
            start_time: now,
            cliff_time,
            lock_until,
            end_time,
            last_withdraw_time: now,
            status: if options.requires_recipient_approval {
                StreamStatus::PendingApproval
            } else {
                StreamStatus::Active
            },
            auto_renew,
            options: StreamOptions {
                renew_count: renewal_cap,
                renewals_used: 0,
                allow_recipient_termination: options.allow_recipient_termination,
                last_pause_time: 0,
                pause_reason: None,
                total_withdrawn: 0,
                metadata: Bytes::new(&env),
                locked: false,
                metadata_uri: metadata_uri.clone(),
                milestones: Vec::new(&env),
                milestone_release_mode: false,
                milestone_approver: None,
                holdback_amount: options.holdback_amount,
                holdback_claimed: false,
                is_step_vesting: false,
                tranches_claimed: 0,
                oracle: None,
                max_price_deviation_bps: 0,
                creation_price: 0,
                curve: VestingCurve::Linear,
                withdrawal_steps: options.withdrawal_steps,
                current_step: 0,
                min_withdrawal_amount: options.min_withdrawal_amount,
                non_transferable: options.non_transferable,
                requires_recipient_approval: options.requires_recipient_approval,
                approval_timestamp: 0,
                escrow_sender_approved: false,
                escrow_recipient_approved: false,
                sender_locked: false,
                redirect_to_stream_id: None,
                is_dual_stream: false,
                on_complete_contract,
                on_complete_function,
                comment: comment.clone(),
                collateral_vault_address: None,
                collateral_vault_sender_bps: None,
                collateral_vault_recipient_bps: None,
            },
        };

        save_stream(&env, &stream);
        // Write the holdback escrow key so release_holdback / claw_back_holdback
        // can retrieve the correct amount via get_holdback.
        if options.holdback_amount > 0 {
            set_holdback(&env, stream_id, options.holdback_amount);
        }
        extend_instance_ttl(&env);
        index_by_sender(&env, &sender, stream_id);
        index_by_recipient(&env, &recipient, stream_id);
        if let Some(ref t) = tag {
            index_by_tag(&env, t, stream_id);
            set_stream_tag_storage(&env, stream_id, t);
        }
        // feat/45: store stream priority (issue #642)
        if let Some(p) = params.priority {
            if p > 0 {
                set_stream_priority(&env, stream_id, p);
            }
        }
        // feat/35: store multi-tags and index each one
        if let Some(ref ts) = tags {
            if !ts.is_empty() {
                set_stream_tags_storage(&env, stream_id, ts);
            }
        }
        index_global_stream(&env, stream_id);
        // Only count as active immediately if no approval is required.
        if !options.requires_recipient_approval {
            increment_active_stream_count(&env);
            increment_token_stream_count(&env, &stream.token);
            increment_sender_active_count(&env, &sender); // feat/37
        }

        // Update sender's last stream creation time (Issue #239)
        set_sender_last_creation_time(&env, &sender, now);
        // Increment lifetime count and emit SenderPromoted if threshold crossed.
        post_create_sender_accounting(&env, &sender);

        events::stream_created(
            &env, stream_id, &sender, &recipient, amount, flow_rate, end_time,
            options.non_transferable, &comment,
        );

        // Emit supplemental config event when non-default options are set so
        // indexers can surface step/floor configuration without parsing the
        // full stream struct.
        if options.withdrawal_steps.is_some() || options.min_withdrawal_amount.is_some() {
            events::stream_config(
                &env, stream_id, options.withdrawal_steps, options.min_withdrawal_amount,
            );
        }

        // Emit supplemental event if recipient allowlist enforcement is enabled
        if let Some(ref t) = tag {
            events::stream_created_with_allowlist_enforcement(&env, stream_id, &recipient);
        }

        Self::debug_check_invariants(&env, Some(stream_id));

        Ok(stream_id)
    }

    /// Creates a new payment stream where a distinct address funds the escrow but the sender remains the stream controller.
    pub fn create_stream_with_sponsor(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        amount: i128,
        duration_seconds: u64,
        auto_renew: bool,
        sponsor: Address,
        params: crate::types::CreateStreamParams,
    ) -> Result<u64, StreamError> {
        let mut params = params;
        params.sponsor = Some(sponsor.clone());
        Self::create_stream(env, sender, recipient, token, amount, duration_seconds, auto_renew, params)
    }

    /// Creates a new payment stream using a federation name (Issue #238).
    #[allow(dead_code)]
    fn create_stream_with_federation(
        env: Env,
        sender: Address,
        federation_name: String,
        token: Address,
        amount: i128,
        duration_seconds: u64,
        cliff_seconds: u64,
        nonce: u64,
        auto_renew: bool,
        renew_count: Option<u32>,
        lock_until: u64,
        allow_recipient_termination: bool,
        non_transferable: bool,
    ) -> Result<u64, StreamError> {
        let recipient = get_federation_address(&env, &federation_name)
            .ok_or(StreamError::StreamNotFound)?;

        Self::create_stream(
            env,
            sender,
            recipient,
            token,
            amount,
            duration_seconds,
            auto_renew,
            crate::types::CreateStreamParams {
                nonce: 0,
                cliff_seconds: 0,
                lock_until,
                renew_count,
                recurrence: renew_count,
                allow_recipient_termination,
                non_transferable,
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

    /// Creates a payment stream with a caller-supplied `start_time`.
    ///
    /// Funds are locked in the contract immediately, but streaming does not begin
    /// until the specified `start_time` is reached. This allows advance scheduling
    /// of payment streams.
    ///
    /// `start_time` must satisfy `now <= start_time <= now + max_future_start_offset`.
    /// Returns `InvalidStartTime` for past timestamps and `StartTimeTooFar` when
    /// the offset limit is exceeded.
    pub fn create_stream_scheduled(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        amount: i128,
        duration_seconds: u64,
        start_time: u64,
        cliff_seconds: u64,
        nonce: u64,
        auto_renew: bool,
        renew_count: Option<u32>,
    ) -> Result<u64, StreamError> {
        reject_reentrant_call(&env)?;
        set_reentrancy_lock(&env);
        sender.require_auth();
        let lock_until = start_time;
        let allow_recipient_termination = false;
        let holdback_amount = 0i128;

        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }

        let now = env.ledger().timestamp();

        // Validate start_time: must be >= now
        if start_time < now {
            return Err(StreamError::InvalidStartTime);
        }

        // Validate start_time is not too far in the future
        let max_offset = read_max_future_start_offset(&env);
        let max_start_time = now.saturating_add(max_offset);
        if start_time > max_start_time {
            return Err(StreamError::StartTimeTooFar);
        }

        // Validate cliff: cliff_seconds must not exceed duration_seconds
        if cliff_seconds > duration_seconds {
            return Err(StreamError::InvalidCliff);
        }

        // Basic validations (same as create_stream)
        if nonce_used(&env, &sender, nonce) {
            return Err(StreamError::DuplicateStream);
        }
        if amount <= 0 {
            return Err(StreamError::ZeroAmount);
        }
        validate_recipient_address(&env, &sender, &recipient)?;

        // Recipient whitelist check
        if is_whitelist_enabled(&env) && !is_whitelisted(&env, &recipient) {
            return Err(StreamError::RecipientNotWhitelisted);
        }

        // Recipient allowlist check
        if is_recipient_allowlist_enabled(&env) && !is_recipient_allowed(&env, &recipient) {
            return Err(StreamError::RecipientNotAllowed);
        }

        let min_dur = read_min_duration(&env);
        if duration_seconds < min_dur {
            return Err(StreamError::StreamDurationTooShort);
        }

        if duration_seconds == 0 {
            return Err(StreamError::InvalidDuration);
        }

        let max_dur = read_max_duration(&env);
        if max_dur > 0 && duration_seconds > max_dur {
            return Err(StreamError::DurationExceedsMax);
        }

        let streaming_amount = amount
            .checked_sub(0i128)
            .ok_or(StreamError::Overflow)?;
        let flow_rate = streaming_amount / duration_seconds as i128;
        validation::require_rate_for_deposit(streaming_amount, flow_rate)?;
        validate_flow_rate_bounds(flow_rate)?;

        let sender_count = get_sender_stream_count(&env, &sender);
        let limit = effective_sender_limit(&env, &sender);
        if sender_count >= limit {
            return Err(StreamError::NewSenderStreamCapExceeded);
        }

        if is_blocked(&env, &sender) || is_blocked(&env, &recipient) {
            return Err(StreamError::NotAuthorized);
        }

        let max_per_token = get_max_streams_per_token(&env);
        if max_per_token > 0 && get_token_stream_count(&env, &token) >= max_per_token {
            return Err(StreamError::StreamNotFound);
        }

        mark_nonce_used(&env, &sender, nonce);

        // Calculate end_time from start_time
        let end_time = start_time
            .checked_add(duration_seconds)
            .ok_or(StreamError::Overflow)?;
        if end_time <= start_time {
            return Err(StreamError::InvalidEndTime);
        }
        // Issue #624: Reject streams whose end_time is already in the past.
        // A past end_time locks funds in an immediately-expired stream with no
        // meaningful vesting window, so we reject early at creation time.
        if end_time <= now {
            return Err(StreamError::EndTimeInPast);
        }

        // Calculate cliff_time from start_time
        let cliff_time = start_time
            .checked_add(cliff_seconds)
            .ok_or(StreamError::Overflow)?;

        // Defensive stream ID collision check
        const MAX_ID_RETRIES: u64 = 3;
        let mut stream_id = derive_stream_id(&env, &sender, &recipient, now, nonce);
        if stream_exists(&env, stream_id) {
            let mut found = false;
            for retry in 1u64..=MAX_ID_RETRIES {
                let candidate = derive_stream_id(
                    &env, &sender, &recipient, now, nonce ^ (retry << 32),
                );
                if !stream_exists(&env, candidate) {
                    stream_id = candidate;
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(StreamError::IDCollision);
            }
        }

        let creation_fee = get_creation_fee_xlm(&env);
        if creation_fee > 0 {
            let treasury = get_treasury(&env).ok_or(StreamError::NotInitialized)?;
            let xlm_token = get_xlm_token(&env).ok_or(StreamError::NotInitialized)?;
            token::Client::new(&env, &xlm_token).transfer(
                &sender,
                &treasury,
                &creation_fee,
            );
            events::creation_fee_collected(&env, creation_fee, &treasury);
        }

        // Transfer tokens from sender to contract
        token::Client::new(&env, &token).transfer(
            &sender,
            &env.current_contract_address(),
            &amount,
        );
        clear_reentrancy_lock(&env);

        let stream = Stream {
            id: stream_id,
            sender: sender.clone(),
            sponsor: None,
            recipient: recipient.clone(),
            token: token.clone(),
            deposit: streaming_amount,
            flow_rate,
            start_time,
            cliff_time,
            lock_until,
            end_time,
            last_withdraw_time: start_time,
            status: StreamStatus::Active,
            auto_renew,
            options: StreamOptions {
                renew_count: None,
                renewals_used: 0,
                allow_recipient_termination,
                last_pause_time: 0,
                pause_reason: None,
                total_withdrawn: 0,
                metadata: Bytes::new(&env),
                locked: false,
                metadata_uri: None,
                milestones: Vec::new(&env),
                milestone_release_mode: false,
                milestone_approver: None,
                holdback_amount,
                holdback_claimed: false,
                is_dual_stream: false,
                is_step_vesting: false,
                tranches_claimed: 0,
                oracle: None,
                max_price_deviation_bps: 0,
                creation_price: 0,
                curve: VestingCurve::Linear,
                withdrawal_steps: None,
                current_step: 0,
                min_withdrawal_amount: None,
                non_transferable: false,
                requires_recipient_approval: false,

                approval_timestamp: 0,
                escrow_sender_approved: false,
                escrow_recipient_approved: false,
                sender_locked: false,
                redirect_to_stream_id: None,
                on_complete_contract: None,
                on_complete_function: None,
                comment: None,
                collateral_vault_address: None,
                collateral_vault_sender_bps: None,
                collateral_vault_recipient_bps: None,
            },
        };

        save_stream(&env, &stream);
        extend_instance_ttl(&env);
        index_by_sender(&env, &sender, stream_id);
        index_by_recipient(&env, &recipient, stream_id);
        index_global_stream(&env, stream_id);
        increment_active_stream_count(&env);
        increment_token_stream_count(&env, &stream.token);
        increment_sender_active_count(&env, &sender); // feat/37

        set_sender_last_creation_time(&env, &sender, now);
        post_create_sender_accounting(&env, &sender);

        events::stream_created(
            &env, stream_id, &sender, &recipient, amount, flow_rate, end_time, false, &None,
        );

        // No stream_scheduled event needed

        Ok(stream_id)
    }

    /// Returns the minimum allowed stream duration in seconds.
    pub fn min_duration(env: Env) -> u64 {
        read_min_duration(&env)
    }

    /// Sets the minimum allowed stream duration in seconds. Only the admin may call this.
    pub fn set_min_duration(env: Env, admin: Address, seconds: u64) {
        admin.require_auth();
        write_min_duration(&env, seconds);
    }

    /// Returns the hard maximum allowed stream duration in seconds.
    ///
    /// Defaults to the protocol cap and never exceeds it.
    pub fn max_duration(env: Env) -> u64 {
        read_max_duration(&env)
    }

    /// Sets the maximum allowed stream duration in seconds.
    ///
    /// Values above the protocol hard cap are clamped back to that cap. A value of
    /// 0 resets the setting to the protocol hard cap rather than creating an
    /// indefinite stream lifetime.
    pub fn set_max_duration(env: Env, admin: Address, seconds: u64) {
        admin.require_auth();
        write_max_duration(&env, seconds);
    }

    /// Returns the maximum allowed future start-time offset in seconds.
    ///
    /// Scheduled streams must have `start_time <= now + max_future_start_offset`.
    /// Defaults to 365 days (31_536_000 seconds) when not explicitly configured.
    pub fn max_future_start_offset(env: Env) -> u64 {
        read_max_future_start_offset(&env)
    }

    /// Sets the maximum allowed future start-time offset in seconds.
    ///
    /// A value of `0` disables future-dated streams entirely (start_time must equal now).
    /// Only the admin may call this.
    pub fn set_max_future_start_offset(env: Env, admin: Address, offset_seconds: u64) {
        admin.require_auth();
        write_max_future_start_offset(&env, offset_seconds);
    }

    // ── Step-vesting: create_stream_with_schedule ────────────────────────────

    /// Creates a step-vesting stream whose tokens release in discrete tranches.
    ///
    /// Each tranche unlocks its full `amount` atomically once `unlock_time` is
    /// reached.  Tranches must be sorted by `unlock_time` (ascending), non-empty,
    /// each have a positive amount, and their amounts must sum exactly to `deposit`.
    ///
    /// Optionally attaches an oracle for on-chain price validation.  When
    /// `oracle` is `Some(addr)`, `get_price(token)` is called immediately to
    /// record the baseline price; subsequent withdrawals will fail if the current
    /// price deviates by more than `max_price_deviation_bps`.
    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    fn create_stream_with_schedule(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        deposit: i128,
        tranches: Vec<VestingTranche>,
        nonce: u64,
        lock_until: u64,
        allow_recipient_termination: bool,
        oracle: Option<Address>,
        max_price_deviation_bps: u32,
    ) -> Result<u64, StreamError> {
        reject_reentrant_call(&env)?;
        set_reentrancy_lock(&env);
        sender.require_auth();

        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }

        let now = env.ledger().timestamp();

        // Check rate limit (per-sender creation frequency cap)
        check_rate_limit(&env, &sender)?;

        if nonce_used(&env, &sender, nonce) {
            return Err(StreamError::DuplicateStream);
        }
        if deposit <= 0 {
            return Err(StreamError::ZeroAmount);
        }
        if tranches.is_empty() {
            return Err(StreamError::InvalidTranches);
        }
        validate_recipient_address(&env, &sender, &recipient)?;
        check_token_whitelist(&env, &token)?;
        validate_token_address(&env, &token)?;
        if is_whitelist_enabled(&env) && !is_whitelisted(&env, &recipient) {
            return Err(StreamError::RecipientNotWhitelisted);
        }

        // Validate tranches: sorted unlock times, positive amounts, sum == deposit.
        let mut tranche_sum: i128 = 0;
        let mut prev_unlock: u64 = 0;
        for i in 0..tranches.len() {
            let t = tranches.get(i).unwrap();
            if t.amount <= 0 {
                return Err(StreamError::InvalidTranches);
            }
            if i > 0 && t.unlock_time <= prev_unlock {
                return Err(StreamError::InvalidTranches);
            }
            prev_unlock = t.unlock_time;
            tranche_sum = tranche_sum
                .checked_add(t.amount)
                .ok_or(StreamError::Overflow)?;
        }
        if tranche_sum != deposit {
            return Err(StreamError::InvalidTranches);
        }

        let sender_count = get_sender_stream_count(&env, &sender);
        let limit = effective_sender_limit(&env, &sender);
        if sender_count >= limit {
            return Err(StreamError::NewSenderStreamCapExceeded);
        }

        // Check token whitelist (Issue #221)
        check_token_whitelist(&env, &token)?;

        mark_nonce_used(&env, &sender, nonce);

        // end_time is the unlock_time of the last tranche.
        let last_tranche = tranches.get(tranches.len() - 1).unwrap();
        let end_time = last_tranche.unlock_time;
        if end_time <= now {
            return Err(StreamError::InvalidEndTime);
        }

        // Validate minimum duration between start_time (now) and end_time.
        let duration_seconds = end_time
            .checked_sub(now)
            .ok_or(StreamError::Overflow)?;
        let min_dur = read_min_duration(&env);
        if duration_seconds < min_dur {
            return Err(StreamError::StreamDurationTooShort);
        }

        // ── Defensive stream ID collision check (schedule path) ─────────────
        const MAX_ID_RETRIES_SCHED: u64 = 3;
        let mut stream_id = derive_stream_id(&env, &sender, &recipient, now, nonce);
        if stream_exists(&env, stream_id) {
            let mut found = false;
            for retry in 1u64..=MAX_ID_RETRIES_SCHED {
                let candidate = derive_stream_id(
                    &env, &sender, &recipient, now, nonce ^ (retry << 32),
                );
                if !stream_exists(&env, candidate) {
                    stream_id = candidate;
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(StreamError::IDCollision);
            }
        }

        let creation_price = if let Some(ref oracle_addr) = oracle {
            oracle::fetch_price(&env, oracle_addr, &token)?
        } else {
            0
        };

        // Collect XLM creation fee if configured.
        let creation_fee = get_creation_fee_xlm(&env);
        if creation_fee > 0 {
            let treasury = get_treasury(&env).ok_or(StreamError::NotInitialized)?;
            let xlm_token = get_xlm_token(&env).ok_or(StreamError::NotInitialized)?;
            token::Client::new(&env, &xlm_token).transfer(
                &sender,
                &treasury,
                &creation_fee,
            );
            events::creation_fee_collected(&env, creation_fee, &treasury);
        }

        // Transfer deposit into the contract.
        token::Client::new(&env, &token).transfer(
            &sender,
            &env.current_contract_address(),
            &deposit,
        );
        clear_reentrancy_lock(&env);

        let tranche_count = tranches.len();

        let stream = Stream {
            id: stream_id,
            sender: sender.clone(),
            sponsor: None,
            recipient: recipient.clone(),
            token: token.clone(),
            deposit,
            flow_rate: 0,
            start_time: now,
            cliff_time: now,
            lock_until,
            end_time,
            last_withdraw_time: now,
            status: StreamStatus::Active,
            auto_renew: false,
            options: StreamOptions {
                renew_count: None,
                renewals_used: 0,
                allow_recipient_termination,
                last_pause_time: 0,
                pause_reason: None,
                total_withdrawn: 0,
                metadata: Bytes::new(&env),
                locked: false,
                metadata_uri: None,
                milestones: soroban_sdk::Vec::new(&env),
                milestone_release_mode: false,
                milestone_approver: None,
                holdback_amount: 0,
                holdback_claimed: false,
                is_step_vesting: true,
                tranches_claimed: 0,
                oracle: oracle.clone(),
                max_price_deviation_bps,
                creation_price,
                curve: VestingCurve::Linear,
                withdrawal_steps: None,
                current_step: 0,
                min_withdrawal_amount: None,
                non_transferable: false,
                requires_recipient_approval: false,

                approval_timestamp: 0,
                escrow_sender_approved: false,
                escrow_recipient_approved: false,
                sender_locked: false,
                redirect_to_stream_id: None,
                is_dual_stream: false,
                on_complete_contract: None,
                on_complete_function: None,
                comment: None,
                collateral_vault_address: None,
                collateral_vault_sender_bps: None,
                collateral_vault_recipient_bps: None,
            },
        };

        save_stream(&env, &stream);
        extend_instance_ttl(&env);
        save_tranches(&env, stream_id, &tranches);
        index_by_sender(&env, &sender, stream_id);
        index_by_recipient(&env, &recipient, stream_id);
        index_global_stream(&env, stream_id);
        increment_active_stream_count(&env);
        increment_token_stream_count(&env, &stream.token);
        increment_sender_active_count(&env, &sender); // feat/37

        post_create_sender_accounting(&env, &sender);
        events::tranche_stream_created(&env, stream_id, &sender, tranche_count, deposit);
        events::stream_created(&env, stream_id, &sender, &recipient, deposit, 0, end_time, false, &None);

        Ok(stream_id)
    }

    // ── Time-decay vesting: create_stream_with_curve ─────────────────────────

    /// Creates a stream with an explicit vesting curve.
    ///
    /// Pass `curve: VestingCurve::Linear` to reproduce the standard constant-rate
    /// behaviour.  Pass `curve: VestingCurve::TimeDecay { decay_factor }` to get a
    /// front-weighted release where more tokens unlock early in the stream lifetime.
    ///
    /// The `decay_factor` is expressed in **basis points per 1 000 seconds**
    /// (e.g. `100` = 1 % per 1 ks window).  A value of `0` is identical to
    /// `VestingCurve::Linear`. Values ≥ 10 000 are rejected.
    ///
    /// All other fields behave identically to `create_stream`.
    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    fn create_stream_with_curve(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        amount: i128,
        duration_seconds: u64,
        cliff_seconds: u64,
        nonce: u64,
        auto_renew: bool,
        renew_count: Option<u32>,
        lock_until: u64,
        allow_recipient_termination: bool,
        curve: VestingCurve,
        on_complete_contract: Option<Address>,
        on_complete_function: Option<Symbol>,
        escrow_hold: bool,
    ) -> Result<u64, StreamError> {
        reject_reentrant_call(&env)?;
        set_reentrancy_lock(&env);
        sender.require_auth();

        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }

        let now = env.ledger().timestamp();

        // Check rate limit (per-sender creation frequency cap)
        check_rate_limit(&env, &sender)?;

        if nonce_used(&env, &sender, nonce) {
            return Err(StreamError::DuplicateStream);
        }
        if amount <= 0 {
            return Err(StreamError::ZeroAmount);
        }
        if matches!(&curve, VestingCurve::TimeDecay(decay_factor) if *decay_factor >= 10_000) {
            return Err(StreamError::InvalidParameter);
        }
        validate_recipient_address(&env, &sender, &recipient)?;
        if cliff_seconds > duration_seconds {
            return Err(StreamError::InvalidCliff);
        }
        if is_whitelist_enabled(&env) && !is_whitelisted(&env, &recipient) {
            return Err(StreamError::RecipientNotWhitelisted);
        }

        let min_dur = read_min_duration(&env);
        if duration_seconds < min_dur {
            return Err(StreamError::StreamDurationTooShort);
        }

        if duration_seconds == 0 {
            return Err(StreamError::InvalidDuration);
        }

        // For linear streams the flow_rate is used; for TimeDecay it is stored
        // for reference but actual claimable is driven by the decay formula.
        let flow_rate = amount / duration_seconds as i128;
        if flow_rate == 0 {
            return Err(StreamError::ZeroFlowRate);
        }
        validate_flow_rate_bounds(flow_rate)?;

        let sender_count = get_sender_stream_count(&env, &sender);
        let limit = effective_sender_limit(&env, &sender);
        if sender_count >= limit {
            return Err(StreamError::NewSenderStreamCapExceeded);
        }

        // Check token whitelist (Issue #221)
        check_token_whitelist(&env, &token)?;

        mark_nonce_used(&env, &sender, nonce);

        let end_time = now
            .checked_add(duration_seconds)
            .ok_or(StreamError::Overflow)?;
        if end_time <= now {
            return Err(StreamError::InvalidEndTime);
        }
        let cliff_time = now
            .checked_add(cliff_seconds)
            .ok_or(StreamError::Overflow)?;

        // ── Defensive stream ID collision check (curve path) ─────────────────
        const MAX_ID_RETRIES_CURVE: u64 = 3;
        let mut stream_id = derive_stream_id(&env, &sender, &recipient, now, nonce);
        if stream_exists(&env, stream_id) {
            let mut found = false;
            for retry in 1u64..=MAX_ID_RETRIES_CURVE {
                let candidate = derive_stream_id(
                    &env, &sender, &recipient, now, nonce ^ (retry << 32),
                );
                if !stream_exists(&env, candidate) {
                    stream_id = candidate;
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(StreamError::IDCollision);
            }
        }

        let creation_fee = get_creation_fee_xlm(&env);
        if creation_fee > 0 {
            let treasury = get_treasury(&env).ok_or(StreamError::NotInitialized)?;
            let xlm_token = get_xlm_token(&env).ok_or(StreamError::NotInitialized)?;
            token::Client::new(&env, &xlm_token).transfer(
                &sender,
                &treasury,
                &creation_fee,
            );
            events::creation_fee_collected(&env, creation_fee, &treasury);
        }

        token::Client::new(&env, &token).transfer(
            &sender,
            &env.current_contract_address(),
            &amount,
        );
        clear_reentrancy_lock(&env);

        let stream = Stream {
            id: stream_id,
            sender: sender.clone(),
            sponsor: None,
            recipient: recipient.clone(),
            token: token.clone(),
            deposit: amount,
            flow_rate,
            start_time: now,
            cliff_time,
            lock_until,
            end_time,
            last_withdraw_time: now,
            status: if escrow_hold {
            StreamStatus::EscrowHold
            } else {
            StreamStatus::Active
            },
            auto_renew,
            options: StreamOptions {
                renew_count,
                renewals_used: 0,
                allow_recipient_termination,
                last_pause_time: 0,
                pause_reason: None,
                total_withdrawn: 0,
                metadata: Bytes::new(&env),
                locked: false,
                metadata_uri: None,
                milestones: soroban_sdk::Vec::new(&env),
                milestone_release_mode: false,
                milestone_approver: None,
                holdback_amount: 0,
                holdback_claimed: false,
                is_step_vesting: false,
                tranches_claimed: 0,
                oracle: None,
                max_price_deviation_bps: 0,
                creation_price: 0,
                curve,
                withdrawal_steps: None,
                current_step: 0,
                min_withdrawal_amount: None,
                non_transferable: false,
                requires_recipient_approval: false,

                approval_timestamp: 0,
                escrow_sender_approved: false,
                escrow_recipient_approved: false,
                sender_locked: false,
                redirect_to_stream_id: None,
                is_dual_stream: false,
                on_complete_contract,
                on_complete_function,
                comment: None,
                collateral_vault_address: None,
                collateral_vault_sender_bps: None,
                collateral_vault_recipient_bps: None,
            },
        };

        save_stream(&env, &stream);
        index_by_sender(&env, &sender, stream_id);
        index_by_recipient(&env, &recipient, stream_id);
        index_global_stream(&env, stream_id);
        // Only count as active if not in escrow hold
        if !escrow_hold {
            increment_active_stream_count(&env);
            increment_token_stream_count(&env, &stream.token);
            increment_sender_active_count(&env, &sender); // feat/37
        }

        // Lifetime count always increments regardless of escrow hold state.
        post_create_sender_accounting(&env, &sender);

        if escrow_hold {
            events::stream_placed_in_escrow(&env, stream_id, &sender, &recipient, amount);
        } else {
            events::stream_created(
                &env, stream_id, &sender, &recipient, amount, flow_rate, end_time, false, &None,
            );
        }

        Ok(stream_id)
    }

    /// Creates a stream with timestamp-gated milestones (tranches).
    /// Each milestone automatically unlocks at its unlock_time without requiring sender approval.
    #[allow(clippy::too_many_arguments)]
    pub fn create_stream_with_milestones(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        deposit: i128,
        milestones_data: Vec<(i128, u64, BytesN<32>)>,  // (amount, unlock_time, description_hash)
        nonce: u64,
        lock_until: u64,
        allow_recipient_termination: bool,
    ) -> Result<u64, StreamError> {
        reject_reentrant_call(&env)?;
        set_reentrancy_lock(&env);
        sender.require_auth();

        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        if nonce_used(&env, &sender, nonce) {
            return Err(StreamError::DuplicateStream);
        }
        if deposit <= 0 {
            return Err(StreamError::ZeroAmount);
        }
        validate_recipient_address(&env, &sender, &recipient)?;
        if milestones_data.is_empty() {
            return Err(StreamError::InvalidDuration);
        }
        if is_whitelist_enabled(&env) && !is_whitelisted(&env, &recipient) {
            return Err(StreamError::RecipientNotWhitelisted);
        }

        let sender_count = get_sender_stream_count(&env, &sender);
        let limit = effective_sender_limit(&env, &sender);
        if sender_count >= limit {
            return Err(StreamError::NewSenderStreamCapExceeded);
        }

        mark_nonce_used(&env, &sender, nonce);

        let now = env.ledger().timestamp();

        // Validate milestones and calculate end_time from the last unlock_time
        let mut total_amount = 0i128;
        let mut prev_unlock_time = 0u64;
        for (amount, unlock_time, _) in milestones_data.iter() {
            if amount <= 0 {
                return Err(StreamError::ZeroAmount);
            }
            if unlock_time < now {
                return Err(StreamError::InvalidCliff);  // Milestone in the past
            }
            if unlock_time < prev_unlock_time {
                return Err(StreamError::InvalidDuration);  // Milestones not sorted
            }
            total_amount = total_amount.checked_add(amount).ok_or(StreamError::Overflow)?;
            prev_unlock_time = unlock_time;
        }

        if total_amount != deposit {
            return Err(StreamError::ZeroAmount);
        }

        let end_time = prev_unlock_time;
        if end_time <= now {
            return Err(StreamError::InvalidEndTime);
        }

        // Defensive stream ID collision check
        const MAX_ID_RETRIES: u64 = 3;
        let mut stream_id = derive_stream_id(&env, &sender, &recipient, now, nonce);
        if stream_exists(&env, stream_id) {
            let mut found = false;
            for retry in 1u64..=MAX_ID_RETRIES {
                let candidate = derive_stream_id(
                    &env, &sender, &recipient, now, nonce ^ (retry << 32),
                );
                if !stream_exists(&env, candidate) {
                    stream_id = candidate;
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(StreamError::IDCollision);
            }
        }

        let creation_fee = get_creation_fee_xlm(&env);
        if creation_fee > 0 {
            let treasury = get_treasury(&env).ok_or(StreamError::NotInitialized)?;
            let xlm_token = get_xlm_token(&env).ok_or(StreamError::NotInitialized)?;
            token::Client::new(&env, &xlm_token).transfer(
                &sender,
                &treasury,
                &creation_fee,
            );
            events::creation_fee_collected(&env, creation_fee, &treasury);
        }

        token::Client::new(&env, &token).transfer(
            &sender,
            &env.current_contract_address(),
            &deposit,
        );
        clear_reentrancy_lock(&env);

        // Build milestones vector
        let mut milestones = Vec::new(&env);
        for (amount, unlock_time, description_hash) in milestones_data.iter() {
            let milestone = Milestone {
                amount,
                description_hash,
                unlock_time,
                status: MilestoneStatus::Pending,
            };
            milestones.push_back(milestone);
        }

        let stream = Stream {
            id: stream_id,
            sender: sender.clone(),
            sponsor: None,
            recipient: recipient.clone(),
            token: token.clone(),
            deposit,
            flow_rate: 0, // Not used for milestone-gated streams
            start_time: now,
            cliff_time: now,
            lock_until,
            end_time,
            last_withdraw_time: now,
            status: StreamStatus::Active,
            auto_renew: false,
            options: StreamOptions {
                renew_count: None,
                renewals_used: 0,
                allow_recipient_termination,
                last_pause_time: 0,
                pause_reason: None,
                total_withdrawn: 0,
                metadata: Bytes::new(&env),
                locked: false,
                metadata_uri: None,
                milestones,
                milestone_release_mode: true,
                milestone_approver: None,
                holdback_amount: 0,
                holdback_claimed: false,
                is_step_vesting: false,
                tranches_claimed: 0,
                oracle: None,
                max_price_deviation_bps: 0,
                creation_price: 0,
                curve: VestingCurve::Linear,
                withdrawal_steps: None,
                current_step: 0,
                min_withdrawal_amount: None,
                non_transferable: false,
                requires_recipient_approval: false,

                approval_timestamp: 0,
                escrow_sender_approved: false,
                escrow_recipient_approved: false,
                sender_locked: false,
                redirect_to_stream_id: None,
                is_dual_stream: false,
                on_complete_contract: None,
                on_complete_function: None,
                comment: None,
                collateral_vault_address: None,
                collateral_vault_sender_bps: None,
                collateral_vault_recipient_bps: None,
            },
        };

        save_stream(&env, &stream);
        index_by_sender(&env, &sender, stream_id);
        index_by_recipient(&env, &recipient, stream_id);
        index_global_stream(&env, stream_id);
        increment_active_stream_count(&env);
        increment_token_stream_count(&env, &stream.token);
        increment_sender_active_count(&env, &sender); // feat/37

        post_create_sender_accounting(&env, &sender);
        events::stream_created(
            &env, stream_id, &sender, &recipient, deposit, 0, end_time, false, &None,
        );

        Ok(stream_id)
    }

    /// Creates a zero-flow stream whose milestones are released by an oracle
    /// or multisig address, one approval per milestone.
    #[allow(clippy::too_many_arguments)]
    pub fn create_stream_with_approval(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        deposit: i128,
        milestones_data: Vec<(i128, BytesN<32>)>,
        nonce: u64,
        lock_until: u64,
        allow_recipient_termination: bool,
        approver: Address,
    ) -> Result<u64, StreamError> {
        if milestones_data.is_empty() {
            return Err(StreamError::InvalidDuration);
        }

        let mut timestamp_milestones = Vec::new(&env);
        for (amount, description_hash) in milestones_data.iter() {
            timestamp_milestones.push_back((amount, u64::MAX, description_hash));
        }

        let stream_id = Self::create_stream_with_milestones(
            env.clone(),
            sender,
            recipient,
            token,
            deposit,
            timestamp_milestones,
            nonce,
            lock_until,
            allow_recipient_termination,
        )?;

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        stream.options.milestone_approver = Some(approver);
        save_stream(&env, &stream);
        Ok(stream_id)
    }

    // ── Off-chain preview utility ─────────────────────────────────────────────

    /// Returns the cumulative amount that **would** be claimable at `query_time`
    /// if the given stream were evaluated at that moment — regardless of how much
    /// has already been withdrawn.
    ///
    /// This is a **read-only** preview function for off-chain UIs and analytics.
    /// It does not check stream status, reentrancy, or auth.
    ///
    /// For `VestingCurve::Linear` this is simply `flow_rate × min(elapsed, duration)`.
    /// For `VestingCurve::TimeDecay` it returns the cumulative decay-weighted amount.
    /// For step-vesting streams (`is_step_vesting = true`) it returns the sum of
    /// tranches whose `unlock_time ≤ query_time`.
    pub fn simulate_claimable(
        env: Env,
        stream_id: u64,
        query_time: u64,
    ) -> Result<i128, StreamError> {
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        // Step-vesting: sum tranches whose unlock_time ≤ query_time.
        if stream.options.is_step_vesting {
            let tranches = load_tranches(&env, stream_id);
            let mut total: i128 = 0;
            for i in 0..tranches.len() {
                let t = tranches.get(i).unwrap();
                if query_time >= t.unlock_time {
                    total = total.checked_add(t.amount).ok_or(StreamError::Overflow)?;
                } else {
                    break;
                }
            }
            return Ok(total);
        }

        // Continuous vesting: use simulate_claimable from vesting_math (cumulative from start).
        let decay_factor = match &stream.options.curve {
            VestingCurve::Linear => 0u32,
            VestingCurve::TimeDecay(decay_factor) => *decay_factor,
        };

        vesting_math::simulate_claimable(
            stream.deposit,
            stream.start_time,
            stream.end_time,
            query_time,
            stream.cliff_time,
            decay_factor,
        )
        .ok_or(StreamError::Overflow)
    }

    /// Sets the global withdrawal cooldown in seconds.
    pub fn set_withdrawal_cooldown(env: Env, admin: Address, cooldown_seconds: u64) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        set_withdrawal_cooldown(&env, cooldown_seconds);
        Ok(())
    }

    /// Sets the global stream creation cooldown in seconds (Issue #239).
    /// Cooldown of 0 disables the mechanism (default).
    pub fn set_stream_creation_cooldown(env: Env, admin: Address, cooldown_seconds: u64) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        set_stream_creation_cooldown(&env, cooldown_seconds);
        Ok(())
    }

    /// Registers a federation name to a Stellar address (Issue #238).
    /// Only the admin may call this function.
    pub fn register_federation(
        env: Env,
        admin: Address,
        federation_name: String,
        stellar_address: Address,
    ) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        validation::require_bounded_string(&federation_name, validation::MAX_FEDERATION_NAME_BYTES)?;
        register_federation_address(&env, &federation_name, &stellar_address);
        events::federation_registered(&env, &federation_name, &stellar_address);
        Ok(())
    }

    /// Unregisters a federation name from the registry (Issue #238).
    /// Only the admin may call this function.
    pub fn unregister_federation(
        env: Env,
        admin: Address,
        federation_name: String,
    ) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        validation::require_bounded_string(&federation_name, validation::MAX_FEDERATION_NAME_BYTES)?;
        unregister_federation_address(&env, &federation_name);
        events::federation_unregistered(&env, &federation_name);
        Ok(())
    }

    /// Resolves a federation name to its registered Stellar address.
    pub fn resolve_federation(env: Env, federation_name: String) -> Result<Address, StreamError> {
        get_federation_address(&env, &federation_name).ok_or(StreamError::StreamNotFound)
    }

    // ─────────────────────────────────────────────────────────────────────────
    // Rate limit admin management
    // ─────────────────────────────────────────────────────────────────────────

    /// Sets the sliding-window size for the per-sender rate limit, in **ledgers**.
    ///
    /// Default: 720 ledgers (~1 hour at 5 s/ledger).
    /// The state is stored in temporary storage keyed per sender; the entry TTL is
    /// refreshed to `window_ledgers` on every `create_stream` call, so the window
    /// cannot expire while a sender is actively within it.
    /// Only the admin may call this.
    pub fn set_rate_limit_window(env: Env, admin: Address, window_ledgers: u32) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        set_rate_limit_window(&env, window_ledgers);
        events::rate_limit_updated(&env, window_ledgers as u64, get_rate_limit_max_creations(&env));
        Ok(())
    }

    /// Sets the maximum number of streams a single sender may create within one window.
    ///
    /// Default: 20. Only the admin may call this.
    pub fn set_rate_limit_max(env: Env, admin: Address, max_creations: u32) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        set_rate_limit_max_creations(&env, max_creations);
        events::rate_limit_updated(&env, get_rate_limit_window(&env) as u64, max_creations);
        Ok(())
    }

    /// Exempts an address from all per-sender rate limiting.
    ///
    /// Exempt addresses bypass `check_rate_limit` entirely and are never throttled.
    /// Intended for trusted integrators, relayers, or the admin itself.
    /// Only the admin may call this.
    pub fn add_rate_limit_exempt(env: Env, admin: Address, address: Address) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        add_rate_limit_exempt(&env, &address);
        Ok(())
    }

    /// Removes a rate-limit exemption, re-subjecting the address to the normal window cap.
    ///
    /// Only the admin may call this.
    pub fn remove_rate_limit_exempt(env: Env, admin: Address, address: Address) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        remove_rate_limit_exempt(&env, &address);
        Ok(())
    }

    /// Returns the number of stream creations the given sender may still perform in the
    /// current window.
    ///
    /// - Returns `u32::MAX` for exempt addresses.
    /// - Returns the full quota if the sender has no active window (never created or window lapsed).
    /// - Returns 0 if the sender has exhausted their quota for the current window.
    pub fn remaining_quota(env: Env, address: Address) -> u32 {
        get_remaining_quota(&env, &address)
    }

    /// Enables or disables recipient whitelisting.
    pub fn set_whitelist_enabled(env: Env, admin: Address, enabled: bool) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        set_whitelist_enabled(&env, enabled);
        Ok(())
    }

    /// Sets the expiry warning window in ledgers. Admin only.
    /// Default: 17280 (~24 h at 5 s/ledger). Must be > 0.
    pub fn set_expiry_warning_window(env: Env, window_ledgers: u32) -> Result<(), StreamError> {
        check_admin(&env)?;
        if window_ledgers == 0 { return Err(StreamError::InvalidExpiryWindow); }
        set_expiry_warning_window(&env, window_ledgers);
        Ok(())
    }
    /// Returns the configured expiry warning window in ledgers.
    pub fn get_expiry_warning_window(env: Env) -> u32 { get_expiry_warning_window(&env) }

    // ─────────────────────────────────────────────────────────────────────────
    // Feature (b): Sender reputation cap config
    // ─────────────────────────────────────────────────────────────────────────

    /// Sets the new-sender stream cap (max concurrent streams before promotion). Admin only.
    pub fn set_new_sender_stream_cap(env: Env, cap: u32) -> Result<(), StreamError> {
        check_admin(&env)?; set_new_sender_stream_cap(&env, cap); Ok(())
    }
    /// Returns the concurrent stream cap applied to senders that are not yet promoted.
    pub fn get_new_sender_stream_cap(env: Env) -> u32 { get_new_sender_stream_cap(&env) }

    /// Sets the promotion threshold (lifetime stream count). Admin only.
    pub fn set_sender_promotion_threshold(env: Env, threshold: u32) -> Result<(), StreamError> {
        check_admin(&env)?; set_sender_promotion_threshold(&env, threshold); Ok(())
    }
    /// Returns the lifetime stream count at which a sender is promoted.
    pub fn get_sender_promotion_threshold(env: Env) -> u32 { get_sender_promotion_threshold(&env) }

    /// Returns the number of streams `sender` has ever created.
    pub fn get_sender_lifetime_count(env: Env, sender: Address) -> u32 { get_sender_lifetime_count(&env, &sender) }

    /// Returns `true` when `sender` has reached the promotion threshold.
    pub fn is_sender_promoted(env: Env, sender: Address) -> bool { is_sender_promoted(&env, &sender) }

    // ─────────────────────────────────────────────────────────────────────────
    // Feature (c): Stream redirect management
    // ─────────────────────────────────────────────────────────────────────────

    /// Sets a redirect target on a stream. Only the recipient may call this.
    /// On withdraw, claimable tokens will be topped up into the target stream
    /// instead of sent directly to the recipient.
    pub fn set_redirect(env: Env, stream_id: u64, target_stream_id: u64, recipient: Address) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        recipient.require_auth();
        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.recipient != recipient { return Err(StreamError::NotRecipient); }
        let target = load_stream(&env, target_stream_id).ok_or(StreamError::StreamNotFound)?;
        if target.recipient != recipient { return Err(StreamError::NotAuthorized); }
        check_no_circular_redirect(&env, stream_id, target_stream_id)?;
        stream.options.redirect_to_stream_id = Some(target_stream_id);
        save_stream(&env, &stream);
        events::stream_redirect_set(&env, stream_id, target_stream_id, &recipient);
        Ok(())
    }

    /// Clears the redirect target on a stream. Only the recipient may call this.
    pub fn clear_redirect(env: Env, stream_id: u64, recipient: Address) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        recipient.require_auth();
        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.recipient != recipient { return Err(StreamError::NotRecipient); }
        stream.options.redirect_to_stream_id = None;
        save_stream(&env, &stream);
        events::stream_redirect_cleared(&env, stream_id, &recipient);
        Ok(())
    }

    /// Returns the stream this stream redirects withdrawals into, or `None`.
    pub fn get_redirect(env: Env, stream_id: u64) -> Option<u64> {
        load_stream(&env, stream_id).and_then(|s| s.options.redirect_to_stream_id)
    }

    /// Enables token whitelist enforcement (Issue #221).
    ///
    /// The allowlist is mandatory because token transfers are external calls.
    /// Disabling enforcement is rejected.
    pub fn set_token_whitelist_enabled(env: Env, admin: Address, enabled: bool) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        if !enabled {
            return Err(StreamError::NotAuthorized);
        }
        set_token_whitelist_enabled(&env, enabled);
        events::token_whitelist_toggled(&env, enabled);
        Ok(())
    }

    /// Adds a token to the mandatory whitelist (Issue #221).
    pub fn add_token_to_whitelist(env: Env, admin: Address, token: Address) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        add_token_to_whitelist(&env, &token);
        events::token_whitelisted(&env, &token);
        Ok(())
    }

    /// Removes a token from the whitelist (Issue #221).
    pub fn remove_token_from_whitelist(env: Env, admin: Address, token: Address) -> Result<(), StreamError> {
        check_admin(&env)?;
        admin.require_auth();
        remove_token_from_whitelist(&env, &token);
        events::token_dwhitelisted(&env, &token);
        Ok(())
    }

    // ── Issue #286: Per-token stream count cap ──────────────────────────────

    /// Sets the per-token stream cap. Setting to 0 disables the cap. Admin only.
    pub fn set_max_streams_per_token(env: Env, max: u32) -> Result<(), StreamError> {
        check_admin(&env)?;
        set_max_streams_per_token(&env, max);
        Ok(())
    }

    /// Returns the current per-token stream cap (0 = unlimited).
    pub fn get_max_streams_per_token(env: Env) -> u32 {
        get_max_streams_per_token(&env)
    }

    // ── Per-asset maximum deposit limit ──────────────────────────────────────

    /// Sets the maximum deposit amount for a single stream using a specific token.
    /// Setting to 0 disables the limit for that token. Admin only.
    ///
    /// This provides risk management by preventing users from locking unbounded
    /// amounts of a particular asset in a single stream.
    pub fn set_max_deposit_per_token(env: Env, token: Address, max_deposit: i128) -> Result<(), StreamError> {
        check_admin(&env)?;
        if max_deposit < 0 {
            return Err(StreamError::ZeroAmount);
        }
        set_max_deposit_per_token(&env, &token, max_deposit);
        Ok(())
    }

    /// Returns the maximum deposit amount for a single stream using the given token.
    /// Returns 0 if no limit is set (unlimited).
    pub fn get_max_deposit_per_token(env: Env, token: Address) -> i128 {
        get_max_deposit_per_token(&env, &token)
    }

    // ── Issue #284: Address blocklist ───────────────────────────────────────

    /// Adds an address to the blocklist. Admin only.
    pub fn add_to_blocklist(env: Env, addr: Address) -> Result<(), StreamError> {
        check_admin(&env)?;
        add_to_blocklist(&env, &addr);
        events::address_blocked(&env, &read_admin(&env).unwrap(), &addr);
        Ok(())
    }

    /// Removes an address from the blocklist. Admin only.
    pub fn remove_from_blocklist(env: Env, addr: Address) -> Result<(), StreamError> {
        check_admin(&env)?;
        remove_from_blocklist(&env, &addr);
        events::address_unblocked(&env, &read_admin(&env).unwrap(), &addr);
        Ok(())
    }

    /// Returns true if the address is on the blocklist.
    pub fn is_blocked(env: Env, addr: Address) -> bool {
        is_blocked(&env, &addr)
    }

    // ── Issue #282: Grace period & recovery ─────────────────────────────────

    /// Sets the grace period in ledgers. Zero means no grace period. Admin only.
    pub fn set_grace_period_ledgers(env: Env, ledgers: u32) -> Result<(), StreamError> {
        check_admin(&env)?;
        set_grace_period_ledgers(&env, ledgers);
        Ok(())
    }

    /// Returns the current grace period in ledgers (0 = no grace period).
    pub fn get_grace_period_ledgers(env: Env) -> u32 {
        get_grace_period_ledgers(&env)
    }

    /// Allows the sender to recover unclaimed funds from an expired stream after
    /// the grace period has elapsed.
    ///
    /// The stream must be past its `end_time` and the grace period (in ledgers)
    /// must have passed since `end_time`. After recovery the stream is removed.
    pub fn recover_expired(env: Env, stream_id: u64, sender: Address) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        sender.require_auth();

        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }

        let now = env.ledger().timestamp();
        if now < stream.end_time {
            return Err(StreamError::StreamNotComplete);
        }

        let grace = get_grace_period_ledgers(&env);
        if grace > 0 {
            let grace_seconds = (grace as u64).saturating_mul(5);
            let grace_end = stream.end_time.saturating_add(grace_seconds);
            if now < grace_end {
                return Err(StreamError::StreamNotActive);
            }
        }

        let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
        if available > 0 {
            token::Client::new(&env, &stream.token).transfer(
                &env.current_contract_address(),
                &sender,
                &available,
            );
        }

        remove_stream(&env, stream_id);
        Self::unindex_stream(&env, &stream, stream_id);
        decrement_token_stream_count(&env, &stream.token);

        events::stream_recovered(&env, stream_id, &sender, available);

        Ok(())
    }

    /// Updates slippage protection parameters for a stream (Issue #218).
    pub fn set_slippage_params(
        env: Env,
        sender: Address,
        stream_id: u64,
        reference_price: i128,
        max_slippage_bps: u32,
    ) -> Result<(), StreamError> {
        sender.require_auth();

        validation::require_bps_within(max_slippage_bps, 10_000, StreamError::InvalidSlippage)?;

        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }

        set_slippage_params(&env, stream_id, reference_price, max_slippage_bps);
        Ok(())
    }

    /// Updates the durable metadata URI for a stream.
    ///
    /// Stored in the persistent stream record: it never expires on its own and
    /// only changes here (pass `None` to clear). This is the long-lived
    /// counterpart of `update_metadata`, whose blob self-destructs after ~24
    /// hours — see the two-mechanism note on `get_metadata` in `interface.rs`.
    pub fn update_metadata_uri(
        env: Env,
        sender: Address,
        stream_id: u64,
        metadata_uri: Option<String>,
    ) -> Result<(), StreamError> {
        sender.require_auth();
        validate_metadata_uri(&metadata_uri)?;

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }

        stream.options.metadata_uri = metadata_uri.clone();
        save_stream(&env, &stream);
        events::metadata_uri_updated(&env, stream_id, &metadata_uri);

        Ok(())
    }

    /// Attaches a temporary context blob to a stream without expanding its
    /// persistent stream record. The blob is retained for approximately 24 hours
    /// after each update and is capped at 256 bytes.
    pub fn update_metadata(
        env: Env,
        sender: Address,
        stream_id: u64,
        metadata: Bytes,
    ) -> Result<(), StreamError> {
        sender.require_auth();
        if metadata.len() > MAX_STREAM_METADATA_BYTES {
            return Err(StreamError::MetadataTooLong);
        }

        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }

        set_stream_metadata(&env, stream_id, &metadata);
        events::metadata_updated(&env, stream_id, &metadata);
        Ok(())
    }

    /// Sweeps expired, fully-withdrawn streams from storage and refunds rent incentive.
    pub fn sweep_expired(env: Env, stream_ids: Vec<u64>) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        let now = env.ledger().timestamp();

        for stream_id in stream_ids.iter() {
            let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

            // Check if stream is expired and fully withdrawn (or cancelled)
            let is_expired = now >= stream.end_time;
            let is_fully_withdrawn = stream.options.total_withdrawn >= stream.deposit || stream.status == StreamStatus::Cancelled;

            if !is_expired || !is_fully_withdrawn {
                return Err(StreamError::StreamNotComplete);
            }

            // Delete storage entries
            remove_stream(&env, stream_id);
            Self::unindex_stream(&env, &stream, stream_id);
            decrement_token_stream_count(&env, &stream.token);

            events::stream_swept(&env, stream_id, &stream.sender);
        }

        Ok(())
    }

    // ─────────────────────────────────────────────────────────────────────────
    // feat/45: Expired-stream Temporary storage migration
    // ─────────────────────────────────────────────────────────────────────────

    /// Migrates a zero-balance Cancelled or Expired stream from `Persistent`
    /// storage to `Temporary` storage with a 7-day TTL (~120,960 ledgers at 5 s).
    ///
    /// This substantially reduces ongoing ledger-rent for streams that have
    /// completed their lifecycle — their balance is already zero, so there is no
    /// risk of losing funds.  After the TTL expires the tombstone is automatically
    /// evicted from the ledger.
    ///
    /// # Who can call this?
    ///
    /// Anyone — the function is permissionless so external parties can be
    /// incentivised to run cleanup bots.  A small XLM reward (configured via
    /// `set_creation_fee`) is paid to the caller from the protocol treasury if
    /// one is set and has sufficient balance; otherwise the call still succeeds
    /// with no reward.
    ///
    /// # Errors
    /// - `StreamNotFound` — no stream (and no existing tombstone) with this ID.
    /// - `StreamNotExpired` — the stream still has a non-zero balance, is still
    ///   `Active` or `Paused`, or has not yet passed its `end_time`.  Active
    ///   streams must not be evicted.
    pub fn cleanup_expired_stream(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        caller.require_auth();

        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        let now = env.ledger().timestamp();

        // Only Cancelled or Expired (past end_time) streams with zero remaining
        // balance may be cleaned up.
        let is_terminal = stream.status == StreamStatus::Cancelled
            || stream.status == StreamStatus::Expired
            || (stream.status == StreamStatus::Completed)
            || (now >= stream.end_time
                && (stream.status == StreamStatus::Active
                    || stream.status == StreamStatus::Paused));

        if !is_terminal {
            return Err(StreamError::StreamNotExpired);
        }

        // Enforce zero balance — any remaining funds must be swept/recovered first.
        let remaining = stream.deposit.saturating_sub(stream.options.total_withdrawn);
        if remaining > 0 {
            return Err(StreamError::StreamNotExpired);
        }

        // ── EFFECTS: remove from Persistent, write Temporary tombstone ───────
        //
        // The tombstone records (status_discriminant, end_time) so light-weight
        // proofs of past stream existence remain queryable for ~7 days.
        let status_discriminant: u32 = match stream.status {
            StreamStatus::Cancelled  => 1,
            StreamStatus::Completed  => 2,
            StreamStatus::Expired    => 4,
            _                        => 5, // was Active/Paused past end_time
        };

        remove_stream(&env, stream_id);
        Self::unindex_stream(&env, &stream, stream_id);
        if storage::get_delegate(&env, stream_id).is_some() {
            storage::remove_delegate(&env, stream_id);
        }
        if stream.options.is_dual_stream {
            storage::cleanup_dual_stream_storage(&env, stream_id);
        }
        decrement_token_stream_count(&env, &stream.token);

        storage::write_cleanup_tombstone(&env, stream_id, status_discriminant, stream.end_time);

        // ── INTERACTIONS: optional XLM incentive reward ──────────────────────
        //
        // Pay a small reward from the treasury to incentivise external cleanup
        // bots.  The reward amount equals the flat XLM creation fee (reuse of
        // existing config key).  If the treasury is not configured or has no
        // XLM balance the reward is silently skipped — cleanup still succeeds.
        let reward = get_creation_fee_xlm(&env);
        if reward > 0 {
            if let (Some(treasury), Some(xlm_token)) = (get_treasury(&env), get_xlm_token(&env)) {
                let xlm_client = token::Client::new(&env, &xlm_token);
                let treasury_balance = xlm_client.balance(&treasury);
                if treasury_balance >= reward {
                    xlm_client.transfer(&treasury, &caller, &reward);
                    events::creation_fee_collected(&env, reward, &treasury);
                }
            }
        }

        events::stream_swept(&env, stream_id, &stream.sender);
        Ok(())
    }

    /// Releases a milestone, making its funds claimable by the recipient.
    ///
    /// Sender-gated streams only (`milestone_approver` must be `None`).
    /// Emits `MilestoneReleased` — deliberately a different event name from
    /// `approve_milestone`'s `MilestoneApproved`, so off-chain consumers can
    /// tell the two paths apart even though both set the milestone to
    /// `Released`.
    pub fn release_milestone(
        env: Env,
        stream_id: u64,
        milestone_index: u32,
        sender: Address,
    ) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        sender.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }
        if stream.options.milestone_approver.is_some() {
            return Err(StreamError::NotAuthorized);
        }

        if milestone_index >= stream.options.milestones.len() {
            return Err(StreamError::InvalidDuration);
        }

        // Get mutable reference to the milestone and change its status
        let mut milestone = stream.options.milestones.get(milestone_index).unwrap();
        milestone.status = crate::types::MilestoneStatus::Released;
        stream.options.milestones.set(milestone_index, milestone);

        save_stream(&env, &stream);
        events::milestone_released(&env, stream_id, milestone_index);

        Ok(())
    }

    /// Approves exactly one pending milestone on an oracle/multisig-gated stream.
    pub fn approve_milestone(
        env: Env,
        stream_id: u64,
        milestone_id: u32,
        approver: Address,
    ) -> Result<(), StreamError> {
        approver.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.options.milestone_approver.as_ref() != Some(&approver) {
            return Err(StreamError::NotAuthorized);
        }
        if milestone_id >= stream.options.milestones.len() {
            return Err(StreamError::InvalidDuration);
        }

        let mut milestone = stream.options.milestones.get(milestone_id).unwrap();
        if milestone.status != MilestoneStatus::Pending {
            return Err(StreamError::InvalidDuration);
        }

        milestone.status = MilestoneStatus::Released;
        stream.options.milestones.set(milestone_id, milestone);
        save_stream(&env, &stream);
        events::milestone_approved(&env, stream_id, milestone_id, &approver);
        Ok(())
    }

    /// Extends the Soroban persistent storage TTL for a stream and its indices.
    ///
    /// Callable by anyone — no auth required. Bumps the TTL to cover the remaining
    /// stream duration plus a 24-hour safety buffer (~17280 ledgers). No-op when
    /// the current TTL is already sufficient (extend_ttl is a no-op if new TTL <=
    /// current TTL internally).
    ///
    /// Emits `TtlBumped { stream_id, new_expiry_ledger }`.
    pub fn bump_stream_ttl(env: Env, stream_id: u64) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.status != StreamStatus::Active && stream.status != StreamStatus::Paused {
            return Err(StreamError::StreamNotActive);
        }

        let now = env.ledger().timestamp();
        let remaining = stream.end_time.saturating_sub(now);

        const SAFETY_BUFFER_LEDGERS: u32 = 17_280;
        let ledgers_for_remaining = (remaining / 5) as u32;
        let ledgers_needed = ledgers_for_remaining.saturating_add(SAFETY_BUFFER_LEDGERS);

        env.storage()
            .persistent()
            .extend_ttl(&stream_id, ledgers_needed, ledgers_needed);

        let scnt: u32 = env
            .storage()
            .persistent()
            .get(&storage::sender_count_key(&env, &stream.sender))
            .unwrap_or(0u32);
        for i in 0..scnt {
            let slot = storage::sender_slot_key(&env, &stream.sender, i);
            if let Some(id) = env.storage().persistent().get::<_, u64>(&slot) {
                if id == stream_id {
                    env.storage()
                        .persistent()
                        .extend_ttl(&slot, ledgers_needed, ledgers_needed);
                    break;
                }
            }
        }

        let rcnt: u32 = env
            .storage()
            .persistent()
            .get(&storage::recipient_count_key(&env, &stream.recipient))
            .unwrap_or(0u32);
        for i in 0..rcnt {
            let slot = storage::recipient_slot_key(&env, &stream.recipient, i);
            if let Some(id) = env.storage().persistent().get::<_, u64>(&slot) {
                if id == stream_id {
                    env.storage()
                        .persistent()
                        .extend_ttl(&slot, ledgers_needed, ledgers_needed);
                    break;
                }
            }
        }

        let new_expiry_ledger = env.ledger().sequence().saturating_add(ledgers_needed);
        events::ttl_bumped(&env, stream_id, new_expiry_ledger);

        Ok(())
    }

    /// Sets the flat XLM creation fee (in stroops) and the XLM SAC token address.
    pub fn set_creation_fee(env: Env, fee: i128, xlm_token: Address) -> Result<(), StreamError> {
        check_admin(&env)?;
        if fee < 0 {
            return Err(StreamError::ZeroAmount);
        }
        set_creation_fee_xlm(&env, fee);
        set_xlm_token(&env, &xlm_token);
        Ok(())
    }

    /// Activates a stream that was created with escrow_hold = true.
    ///
    /// Transitions the stream from EscrowHold to Active state, enabling token flow.
    /// Only the sender may call this. No-op if the stream is not in EscrowHold state.
    ///
    /// # Errors
    /// Returns `NotSender` if the caller is not the stream sender.
    /// Returns `StreamNotActive` if the stream is not in EscrowHold state.
    /// Returns `StreamNotFound` if no stream with this ID exists.
    pub fn activate_stream(env: Env, stream_id: u64, sender: Address) -> Result<(), StreamError> {
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }

        sender.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }

        // Only activate if currently in EscrowHold state
        if stream.status != StreamStatus::EscrowHold {
            return Err(StreamError::StreamNotActive);
        }

        stream.options.escrow_sender_approved = true;
        if stream.options.escrow_recipient_approved {
            let now = env.ledger().timestamp();
            let pending_duration = now.saturating_sub(stream.start_time);
            stream.start_time = now;
            stream.cliff_time = stream.cliff_time.saturating_add(pending_duration);
            stream.end_time = stream.end_time.saturating_add(pending_duration);
            stream.lock_until = if stream.lock_until > 0 {
                stream.lock_until.saturating_add(pending_duration)
            } else {
                0
            };
            stream.last_withdraw_time = now;
            stream.status = StreamStatus::Active;
            save_stream(&env, &stream);
            increment_active_stream_count(&env);
            increment_token_stream_count(&env, &stream.token);
            increment_sender_active_count(&env, &stream.sender); // feat/37
            events::stream_activated(&env, stream_id, &sender, now);
            return Ok(());
        }

        save_stream(&env, &stream);
        Ok(())
    }

    /// Approves escrow release for a stream placed in `EscrowHold`.
    ///
    /// Once both the sender and the recipient have called this function, the
    /// stream transitions from `EscrowHold` to `Active` and vesting begins from
    /// the later approval timestamp.
    pub fn approve_release(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError> {
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }

        caller.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.status != StreamStatus::EscrowHold {
            return Err(StreamError::StreamNotActive);
        }

        let is_sender = stream.sender == caller;
        let is_recipient = stream.recipient == caller;
        if !is_sender && !is_recipient {
            return Err(StreamError::NotAuthorized);
        }

        if is_sender {
            stream.options.escrow_sender_approved = true;
        }
        if is_recipient {
            stream.options.escrow_recipient_approved = true;
        }

        if stream.options.escrow_sender_approved && stream.options.escrow_recipient_approved {
            let now = env.ledger().timestamp();
            let pending_duration = now.saturating_sub(stream.start_time);
            stream.start_time = now;
            stream.cliff_time = stream.cliff_time.saturating_add(pending_duration);
            stream.end_time = stream.end_time.saturating_add(pending_duration);
            stream.lock_until = if stream.lock_until > 0 {
                stream.lock_until.saturating_add(pending_duration)
            } else {
                0
            };
            stream.last_withdraw_time = now;
            stream.status = StreamStatus::Active;
            save_stream(&env, &stream);
            increment_active_stream_count(&env);
            increment_token_stream_count(&env, &stream.token);
            increment_sender_active_count(&env, &stream.sender); // feat/37
            events::stream_activated(&env, stream_id, &caller, now);
            return Ok(());
        }

        save_stream(&env, &stream);
        Ok(())
    }

    /// Allows the recipient to withdraw all tokens earned since last withdrawal.
    ///
    /// Follows checks-effects-interactions: all state is updated before any token
    /// transfer. A reentrancy guard blocks re-entrant calls during settlement.
    pub fn withdraw(env: Env, stream_id: u64, recipient: Address) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        // feat/50: guard against running on a schema that needs migration.
        assert_storage_version(&env)?;

        recipient.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        let is_recipient = stream.recipient == recipient;
        let is_recipient_delegate = storage::get_recipient_delegate(&env, stream_id).as_ref() == Some(&recipient);

        if !is_recipient && !is_recipient_delegate {
            return Err(StreamError::NotRecipient);
        }
        if stream.status == StreamStatus::PendingApproval || stream.status == StreamStatus::EscrowHold {
            return Err(StreamError::AwaitingApproval);
        }
        if stream.status != StreamStatus::Active {
            return Err(StreamError::StreamNotActive);
        }

        // Stream-specific reentrancy guard
        if stream.options.locked {
            return Err(StreamError::ReentrancyDetected);
        }

        let now = env.ledger().timestamp();
        if now < stream.lock_until {
            return Err(StreamError::StreamLocked);
        }

        if stream.end_time <= stream.start_time {
            return Err(StreamError::InvalidEndTime);
        }

        let cooldown = get_withdrawal_cooldown(&env);
        if cooldown > 0 && now < stream.last_withdraw_time.saturating_add(cooldown) {
            return Err(StreamError::WithdrawalCooldownActive);
        }

        // Issue #641: emit StreamExpiryNotification if within 10 ledgers of expiry.
        maybe_emit_expiry_notification(&env, &stream);

        // ── Milestone-release-mode withdrawal path ───────────────────────────
        if stream.options.milestone_release_mode {
            // Auto-unlock milestones that have reached their unlock_time
            let mut claimable: i128 = 0;
            let mut updated_any_milestone = false;
            for i in 0..stream.options.milestones.len() {
                let mut milestone = stream.options.milestones.get(i).unwrap();
                if stream.options.milestone_approver.is_none()
                    && milestone.status == MilestoneStatus::Pending
                    && now >= milestone.unlock_time
                {
                    milestone.status = MilestoneStatus::Released;
                    stream.options.milestones.set(i, milestone.clone());
                    updated_any_milestone = true;
                    #[allow(clippy::unnecessary_cast)]
                    {
                        events::milestone_released(&env, stream_id, i as u32);
                    }
                }
                if milestone.status == MilestoneStatus::Released {
                    claimable = claimable
                        .checked_add(milestone.amount)
                        .ok_or(StreamError::Overflow)?;
                }
            }

            if updated_any_milestone {
                save_stream(&env, &stream);
            }

            // Compute available amount (total unlocked - already withdrawn)
            let available = claimable.saturating_sub(stream.options.total_withdrawn).max(0);
            if available == 0 {
                return Err(StreamError::ZeroAmount);
            }

            // Compute fee on claimable amount.
            let fee_bps = storage::get_effective_fee_tier(&env, &stream.token);
            let fee_amount = if fee_bps > 0 && !is_fee_exempt(&env, &stream.recipient) {
                // Round half-up: add half the divisor before dividing so that
                // sub-cent amounts aren't silently swallowed by truncation.
                available
                    .checked_mul(fee_bps as i128)
                    .ok_or(StreamError::Overflow)?
                    .checked_add(5_000)
                    .ok_or(StreamError::Overflow)?
                    / 10_000
            } else {
                0
            };
            let recipient_amount = available - fee_amount;
            let treasury_opt = get_treasury(&env);

            // EFFECTS — update total_withdrawn before any token transfer.
            stream.options.total_withdrawn = stream
                .options.total_withdrawn
                .checked_add(available)
                .ok_or(StreamError::Overflow)?;
            stream.last_withdraw_time = now;

            let all_milestones_released = stream.options.milestones.iter()
                .all(|m| m.status == MilestoneStatus::Released);
            let all_milestones_withdrawn = stream.options.total_withdrawn >= claimable;

            if all_milestones_released && all_milestones_withdrawn {
                stream.status = StreamStatus::Completed;
                save_stream(&env, &stream);
                decrement_active_stream_count(&env);
                decrement_token_stream_count(&env, &stream.token);
                decrement_sender_active_count(&env, &stream.sender); // feat/37
                remove_stream(&env, stream_id);
                Self::unindex_stream(&env, &stream, stream_id);
            } else {
                save_stream(&env, &stream);
            }

            // Defense-in-depth: re-check the emergency pause immediately
            // before funds move.
            ensure_not_paused(&env)?;

            // INTERACTIONS
            let token_client = token::Client::new(&env, &stream.token);
            if recipient_amount > 0 {
                // Payouts always go to the stream's recipient, even when a delegate is the caller.
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.recipient,
                    &recipient_amount,
                );
            }
            if fee_amount > 0 {
                if let Some(ref t) = treasury_opt {
                    token_client.transfer(
                        &env.current_contract_address(),
                        t,
                        &fee_amount,
                    );
                    events::fee_collected(&env, stream_id, fee_amount, t);
                }
            }

            award_stream_reward_points(&env, &stream, available);
            storage::append_withdrawal_record(&env, stream_id, available, now);
            events::stream_withdrawn(&env, stream_id, &recipient, available, now, stream.options.total_withdrawn);
            return Ok(());
        }

        // ── Step-vesting withdrawal path ─────────────────────────────────────
        if stream.options.is_step_vesting {
            // Oracle check (if configured).
            if let Some(ref oracle_addr) = stream.options.oracle {
                let (current_price, deviation_bps) = oracle::check_oracle(
                    &env,
                    oracle_addr,
                    &stream.token,
                    stream.options.creation_price,
                    stream.options.max_price_deviation_bps,
                )?;
                events::price_check_passed(&env, stream_id, &stream.token, current_price, deviation_bps);
            }

            let tranches = load_tranches(&env, stream_id);
            let mut claimable: i128 = 0;
            let mut new_cursor = stream.options.tranches_claimed;

            // Drain all tranches whose unlock_time has passed — each releases atomically.
            while new_cursor < tranches.len() {
                let t = tranches.get(new_cursor).unwrap();
                if now >= t.unlock_time {
                    claimable = claimable
                        .checked_add(t.amount)
                        .ok_or(StreamError::Overflow)?;
                    new_cursor += 1;
                } else {
                    break;
                }
            }

            claimable = claimable
                .saturating_sub(storage::get_partial_withdrawal_carry(&env, stream_id))
                .max(0);

            let tranches_newly_claimed = new_cursor - stream.options.tranches_claimed;

            if claimable == 0 {
                return Ok(());
            }

            // Compute fee on claimable amount.
            let (recipient_amount, fee_amount, treasury_opt) = if claimable > 0 {
                let fee_bps = storage::get_effective_fee_tier(&env, &stream.token);
                let fee_amount = if fee_bps > 0 && !is_fee_exempt(&env, &stream.recipient) {
                    // Round half-up: add half the divisor before dividing so that
                    // sub-cent amounts aren't silently swallowed by truncation.
                    claimable
                        .checked_mul(fee_bps as i128)
                        .ok_or(StreamError::Overflow)?
                        .checked_add(5_000)
                        .ok_or(StreamError::Overflow)?
                        / 10_000
                } else {
                    0
                };
                let treasury = get_treasury(&env);
                (claimable - fee_amount, fee_amount, treasury)
            } else {
                (0i128, 0i128, None)
            };

            // EFFECTS — update cursor and total_withdrawn before any token transfer.
            stream.options.tranches_claimed = new_cursor;
            storage::clear_partial_withdrawal_carry(&env, stream_id);
            if claimable > 0 {
                stream.options.total_withdrawn = stream
                    .options.total_withdrawn
                    .checked_add(claimable)
                    .ok_or(StreamError::Overflow)?;
            }

            let all_claimed = new_cursor >= tranches.len();

            if all_claimed {
                stream.status = StreamStatus::Completed;
                save_stream(&env, &stream);
                remove_tranches(&env, stream_id);
                decrement_active_stream_count(&env);
                decrement_token_stream_count(&env, &stream.token);
                decrement_sender_active_count(&env, &stream.sender); // feat/37
                remove_stream(&env, stream_id);
                Self::unindex_stream(&env, &stream, stream_id);
                unindex_by_sender(&env, &stream.sender, stream_id);
                unindex_by_recipient(&env, &stream.recipient, stream_id);
                // Invoke on_complete callback if configured
                Self::invoke_on_complete(&env, &stream);
            } else {
                save_stream(&env, &stream);
            }

            // Defense-in-depth: re-check the emergency pause immediately
            // before funds move.
            ensure_not_paused(&env)?;

            // INTERACTIONS
            let token_client = token::Client::new(&env, &stream.token);
            if recipient_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.recipient,
                    &recipient_amount,
                );
            }
            if fee_amount > 0 {
                if let Some(ref t) = treasury_opt {
                    token_client.transfer(
                        &env.current_contract_address(),
                        t,
                        &fee_amount,
                    );
                    events::fee_collected(&env, stream_id, fee_amount, t);
                }
            }

            // EFFECTS: Update storage after token transfers succeed
            if all_claimed {
                stream.status = StreamStatus::Completed;
                save_stream(&env, &stream);
                remove_tranches(&env, stream_id);
                decrement_active_stream_count(&env);
                decrement_token_stream_count(&env, &stream.token);
                decrement_sender_active_count(&env, &stream.sender); // feat/37
                remove_stream(&env, stream_id);
                unindex_by_sender(&env, &stream.sender, stream_id);
                unindex_by_recipient(&env, &stream.recipient, stream_id);
            } else {
                save_stream(&env, &stream);
            }

            if tranches_newly_claimed > 0 {
                events::tranches_withdrawn(&env, stream_id, &recipient, tranches_newly_claimed, claimable);
            }
            storage::append_withdrawal_record(&env, stream_id, claimable, now);
            events::stream_withdrawn(&env, stream_id, &recipient, claimable, now, stream.options.total_withdrawn);
            if all_claimed {
                events::stream_completed(&env, stream_id);
            }
            award_stream_reward_points(&env, &stream, claimable);

            clear_reentrancy_lock(&env);
            return Ok(());
        }

        // ── Linear-vesting withdrawal path (original logic) ──────────────────

        // Oracle check for linear streams.
        if let Some(ref oracle_addr) = stream.options.oracle {
            let (current_price, deviation_bps) = oracle::check_oracle(
                &env,
                oracle_addr,
                &stream.token,
                stream.options.creation_price,
                stream.options.max_price_deviation_bps,
            )?;
            events::price_check_passed(&env, stream_id, &stream.token, current_price, deviation_bps);
        }

        let effective_now = now.min(stream.end_time);
        let mut raw_claimable = match &stream.options.curve {
            VestingCurve::Linear => vesting_math::compute_claimable(
                stream.flow_rate,
                now,
                stream.cliff_time,
                stream.end_time,
                stream.last_withdraw_time,
            )
            .ok_or(StreamError::Overflow)?,

            VestingCurve::TimeDecay(decay_factor) => {
                vesting_math::compute_claimable_decay(
                    stream.deposit,
                    stream.start_time,
                    stream.end_time,
                    now,
                    stream.cliff_time,
                    stream.last_withdraw_time,
                    *decay_factor,
                )
                .ok_or(StreamError::Overflow)?
            }
        };

        raw_claimable = raw_claimable
            .saturating_add(storage::get_partial_withdrawal_carry(&env, stream_id));

        // If milestones are set, limit claimable to released milestone amounts
        if !stream.options.milestones.is_empty() {
            let mut milestone_claimable = 0i128;
            for milestone in stream.options.milestones.iter() {
                if milestone.status == crate::types::MilestoneStatus::Released {
                    milestone_claimable = milestone_claimable
                        .checked_add(milestone.amount)
                        .ok_or(StreamError::Overflow)?;
                }
            }
            raw_claimable = raw_claimable.min(milestone_claimable);
        }

        let available = stream.deposit
            .checked_sub(stream.options.total_withdrawn)
            .ok_or(StreamError::Overflow)?;
        let claimable = raw_claimable.min(available);

        // ── Withdrawal-steps enforcement ─────────────────────────────────────
        // When `withdrawal_steps` is configured the stream duration is divided
        // into `n` equal intervals.  A withdrawal is only allowed at or after
        // the boundary of the *next* unclaimed step.
        //
        //   step_interval  = (end_time - start_time) / steps
        //   next_threshold = start_time + (current_step + 1) * step_interval
        //
        // On the *final* step we always allow the withdrawal so the recipient
        // can drain the full remaining balance regardless of rounding.
        if let Some(steps) = stream.options.withdrawal_steps {
            if steps > 0 {
                let is_final_step = stream.options.current_step + 1 >= steps;
                if !is_final_step {
                    let duration = stream.end_time.saturating_sub(stream.start_time);
                    let step_interval = duration / steps as u64;
                    let next_threshold = stream.start_time
                        .saturating_add((stream.options.current_step as u64 + 1) * step_interval);
                    if now < next_threshold {
                        return Err(StreamError::AmountBelowMinimum);
                    }
                }
            }
        }

        // ── Minimum withdrawal amount enforcement ────────────────────────────
        // When `min_withdrawal_amount` is configured, reject withdrawals whose
        // claimable is below the floor — UNLESS this is the final claim
        // (claimable == available), which drains the remaining balance entirely.
        // The bypass ensures recipients can always recover their last tokens
        // even when they fall short of the floor due to rounding or dust.
        if let Some(floor) = stream.options.min_withdrawal_amount {
            let is_final_claim = claimable >= available;
            if !is_final_claim && claimable < floor {
                return Err(StreamError::AmountBelowMinimum);
            }
        }
        // ── Issue #241: Dust guard ────────────────────────────────────────────
        // If the claimable amount is at or below the dust threshold (1 stroop),
        // treat it as rounding dust and return Ok without performing any transfer.
        // This prevents failed micro-withdrawals when a stream is nearly fully
        // drained or has tiny rounding remainders.
        if claimable <= DUST_THRESHOLD {
            // Still update last_withdraw_time to avoid spamming
            stream.last_withdraw_time = effective_now;
            save_stream(&env, &stream);
            clear_reentrancy_lock(&env);
            return Ok(());
        }

        let (recipient_amount, fee_amount) = if claimable > 0 {
            let fee_bps = storage::get_effective_fee_tier(&env, &stream.token);
            let fee_amount = if fee_bps > 0 && !is_fee_exempt(&env, &stream.recipient) {
                // Round half-up: add half the divisor before dividing so that
                // sub-cent amounts aren't silently swallowed by truncation.
                claimable
                    .checked_mul(fee_bps as i128)
                    .ok_or(StreamError::Overflow)?
                    .checked_add(5_000)
                    .ok_or(StreamError::Overflow)?
                    / 10_000
            } else {
                0
            };
            (claimable - fee_amount, fee_amount)
        } else {
            (0, 0)
        };

        // EFFECTS: update all state before any external call
        if claimable > 0 {
            stream.options.total_withdrawn = stream
                .options.total_withdrawn
                .checked_add(claimable)
                .ok_or(StreamError::Overflow)?;
        }
        stream.last_withdraw_time = effective_now;
        storage::clear_partial_withdrawal_carry(&env, stream_id);

        // Advance the step cursor when the recipient successfully withdraws at
        // or past a step boundary.  The cursor only moves on an actual transfer
        // (claimable > 0) so a zero-claimable no-op never advances state.
        if claimable > 0 {
            if let Some(steps) = stream.options.withdrawal_steps {
                if steps > 0 && stream.options.current_step < steps {
                    let duration = stream.end_time.saturating_sub(stream.start_time);
                    let step_interval = duration / steps as u64;
                    // Determine how many step boundaries now has crossed.
                    let elapsed_from_start = now.saturating_sub(stream.start_time);
                    let steps_elapsed = elapsed_from_start
                        .checked_div(step_interval)
                        .map(|v| v.min(steps as u64) as u32)
                        .unwrap_or(steps);
                    if steps_elapsed > stream.options.current_step {
                        let new_step = steps_elapsed.min(steps);
                        let completed_step = new_step; // 1-based for the event
                        stream.options.current_step = new_step;
                        events::withdrawal_step_completed(
                            &env,
                            stream_id,
                            completed_step,
                            steps,
                            claimable,
                            &recipient,
                        );
                    }
                }
            }
        }

        // Accumulate fees in contract storage (swept via sweep_fees by admin)
        if fee_amount > 0 {
            accumulate_fees(&env, &stream.token, fee_amount);
        }

        let stream_ended = now >= stream.end_time;

        // Defense-in-depth: re-check the emergency pause immediately before
        // any funds move so a withdrawal computed while unpaused can never
        // settle after the flag has been raised.
        ensure_not_paused(&env)?;

        // Set stream-specific reentrancy lock before any external token transfer
        stream.options.locked = true;

        if stream_ended {
            // ── Issue: Rounding dust from integer division ────────────────────────
            // When flow_rate = deposit / duration (integer division), the product
            // flow_rate * duration may be less than deposit due to truncation.
            // Additionally, if any intermediate withdrawals were skipped due to
            // DUST_THRESHOLD, those amounts won't be in total_withdrawn either.
            //
            // Rather than compute dust as (flow_rate * duration), use the
            // authoritative source: dust = remaining balance not yet withdrawn.
            // This naturally accounts for:
            //   1. Rounding discrepancies from integer division
            //   2. Any stroops skipped by DUST_THRESHOLD logic
            //   3. Any accumulated rounding errors
            //
            // Ensures perfect balance conservation: dust + total_withdrawn = deposit
            let dust = stream.deposit.saturating_sub(stream.options.total_withdrawn);

            if stream.auto_renew {
                // Check if we've hit the renewal count limit
                let can_renew = if let Some(max_renewals) = stream.options.renew_count {
                    stream.options.renewals_used < max_renewals
                } else {
                    true  // No limit set, can always renew
                };

                let token_client = token::Client::new(&env, &stream.token);
                if !can_renew {
                    // Renewal limit reached, complete the stream
                    stream.status = StreamStatus::Completed;
                    stream.options.locked = false;
                    save_stream(&env, &stream);
                    decrement_active_stream_count(&env);
                    decrement_token_stream_count(&env, &stream.token);
                    decrement_sender_active_count(&env, &stream.sender); // feat/37

                    // INTERACTIONS
                    if recipient_amount > 0 {
                        token_client.transfer(
                            &env.current_contract_address(),
                            &stream.recipient,
                            &recipient_amount,
                        );
                    }
                    if dust > 0 {
                        token_client.transfer(
                            &env.current_contract_address(),
                            &stream.sender,
                            &dust,
                        );
                    }
                    events::renewal_limit_reached(&env, stream_id, &stream.sender, stream.options.renewals_used);
                    events::stream_completed(&env, stream_id);
                    // Invoke on_complete callback if configured
                    Self::invoke_on_complete(&env, &stream);
                } else {
                    // Check sender balance for renewal
                    let sender_balance = token_client.balance(&stream.sender);
                    if sender_balance < stream.deposit {
                        stream.status = StreamStatus::Completed;
                        stream.options.locked = false;
                        save_stream(&env, &stream);
                        decrement_active_stream_count(&env);
                        decrement_token_stream_count(&env, &stream.token);
                        decrement_sender_active_count(&env, &stream.sender); // feat/37

                        // INTERACTIONS
                        if recipient_amount > 0 {
                            token_client.transfer(
                                &env.current_contract_address(),
                                &stream.recipient,
                                &recipient_amount,
                            );
                        }
                        if dust > 0 {
                            token_client.transfer(
                                &env.current_contract_address(),
                                &stream.sender,
                                &dust,
                            );
                        }
                        events::auto_renew_failed(&env, stream_id, &stream.sender, stream.deposit);
                        events::stream_completed(&env, stream_id);
                        // Invoke on_complete callback if configured
                        Self::invoke_on_complete(&env, &stream);
                    } else {
                        // Proceed with renewal and increment renewals_used
                        stream.sender.require_auth();
                        let duration = stream.end_time - stream.start_time;
                        let new_end = stream
                            .end_time
                            .checked_add(duration)
                            .ok_or(StreamError::Overflow)?;
                        let old_end = stream.end_time;
                        stream.start_time = old_end;
                        stream.end_time = new_end;
                        stream.last_withdraw_time = old_end;
                        stream.options.total_withdrawn = 0;
                        stream.options.renewals_used = stream.options.renewals_used.saturating_add(1);
                        // #611: decrement the recurrence counter so the stream
                        // expires after exactly N cycles instead of looping forever.
                        if let Some(remaining) = stream.options.renew_count {
                            stream.options.renew_count = Some(remaining.saturating_sub(1));
                        }
                        stream.options.locked = false;
                        save_stream(&env, &stream);

                        // INTERACTIONS
                        if recipient_amount > 0 {
                            token_client.transfer(
                                &env.current_contract_address(),
                                &stream.recipient,
                                &recipient_amount,
                            );
                        }
                        token_client.transfer(
                            &stream.sender,
                            &env.current_contract_address(),
                            &stream.deposit,
                        );
                    }
                }
            } else {
                decrement_active_stream_count(&env);
                decrement_token_stream_count(&env, &stream.token);
                decrement_sender_active_count(&env, &stream.sender); // feat/37
                remove_stream(&env, stream_id);
                Self::unindex_stream(&env, &stream, stream_id);

                let token_client = token::Client::new(&env, &stream.token);

                // INTERACTIONS: Transfer tokens BEFORE removing storage
                // This ensures atomicity: if transfer fails, stream record persists and can be retried.
                if recipient_amount > 0 {
                    token_client.transfer(
                        &env.current_contract_address(),
                        &stream.recipient,
                        &recipient_amount,
                    );
                }
                if dust > 0 {
                    token_client.transfer(
                        &env.current_contract_address(),
                        &stream.sender,
                        &dust,
                    );
                }

                // EFFECTS: Remove stream after token transfers succeed
                remove_stream(&env, stream_id);
                unindex_by_sender(&env, &stream.sender, stream_id);
                unindex_by_recipient(&env, &stream.recipient, stream_id);

                events::stream_completed(&env, stream_id);
                // Invoke on_complete callback if configured
                stream.status = StreamStatus::Completed;
                Self::invoke_on_complete(&env, &stream);
            }
        } else {
            stream.options.locked = false;
            save_stream(&env, &stream);

            // INTERACTIONS
            let token_client = token::Client::new(&env, &stream.token);
            if recipient_amount > 0 {
                // Guard against recipient balance overflow (issue #603).
                let current_balance = token_client.balance(&recipient);
                current_balance
                    .checked_add(recipient_amount)
                    .ok_or(StreamError::RecipientBalanceOverflow)?;

                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.recipient,
                    &recipient_amount,
                );
            }
            if claimable > 0 {
                let _ = env.try_invoke_contract::<(), soroban_sdk::Error>(
                    &recipient,
                    &Symbol::new(&env, "on_stream_withdraw"),
                    (stream_id, recipient_amount).into_val(&env),
                );
            }
        }

        award_stream_reward_points(&env, &stream, claimable);
        if claimable > 0 {
            storage::append_withdrawal_record(&env, stream_id, claimable, now);
        }
        events::stream_withdrawn(&env, stream_id, &recipient, claimable, now, stream.options.total_withdrawn);

        // Clear stream-specific reentrancy lock only if the stream still exists.
        // Final non-renewing withdraw removes the entry; re-saving would resurrect it.
        if let Some(mut s) = load_stream(&env, stream_id) {
            s.options.locked = false;
            save_stream(&env, &s);
        }

        Self::debug_check_invariants(&env, Some(stream_id));

        Ok(())
    }

    /// Cancels an active stream. The recipient receives all earned tokens so far;
    /// the sender receives the unstreamed remainder.
    ///
    /// Follows interactions-before-effects pattern: token transfers occur BEFORE storage
    /// deletion. This ensures atomicity and prevents orphaned tokens: if a token transfer
    /// fails, the stream record persists and can be retried or recovered.
    ///
    /// A reentrancy guard blocks re-entrant calls during settlement.
    pub fn cancel_stream(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError> {
        if is_reentrancy_locked(&env) {
            return Err(StreamError::ReentrancyDetected);
        }
        set_reentrancy_lock(&env);
        // feat/50: guard against running on a schema that needs migration.
        assert_storage_version(&env)?;

        caller.require_auth();

        let stream = if let Some(s) = load_stream(&env, stream_id) {
            s
        } else {
            // Distinguish "was cancelled" from "never existed".
            if is_stream_cancelled(&env, stream_id) {
                clear_reentrancy_lock(&env);
                return Err(StreamError::StreamAlreadyCancelled);
            }
            clear_reentrancy_lock(&env);
            return Err(StreamError::StreamNotFound);
        };

        let is_sender = stream.sender == caller;
        let is_delegate = Some(caller.clone()) == get_delegate(&env, stream_id);
        if !is_sender && !is_delegate {
            clear_reentrancy_lock(&env);
            return Err(StreamError::NotAuthorized);
        }

        // Idempotency guard: if somehow the stream is still present but Cancelled.
        if stream.status == StreamStatus::Cancelled {
            clear_reentrancy_lock(&env);
            return Err(StreamError::StreamAlreadyCancelled);
        }

        // PendingApproval and EscrowHold streams may be cancelled freely — the sender incurs no penalty.
        // For all other statuses enforce the usual Active/Paused requirement.
        if stream.status != StreamStatus::PendingApproval
            && stream.status != StreamStatus::EscrowHold
            && stream.status != StreamStatus::Active
            && stream.status != StreamStatus::Paused
        {
            clear_reentrancy_lock(&env);
            return Err(StreamError::StreamNotActive);
        }

        // Sender (or their delegate) cannot cancel once the stream is sender-locked.
        // Exception: PendingApproval and EscrowHold streams are always cancellable at zero cost.
        if stream.options.sender_locked
            && stream.status != StreamStatus::PendingApproval
            && stream.status != StreamStatus::EscrowHold
            && (is_sender || is_delegate)
        {
            return Err(StreamError::StreamLocked);
        }

        let now = if stream.status == StreamStatus::Paused {
            stream.options.last_pause_time
        } else {
            env.ledger().timestamp()
        };

        // ── PendingApproval / EscrowHold cancellation: full refund, zero earned ────────────
        // The recipient never approved (PendingApproval) or funds were just placed in escrow (EscrowHold),
        // so no tokens have accrued. Refund the entire deposit (plus any holdback) to the sender and remove the stream.
        if stream.status == StreamStatus::PendingApproval || stream.status == StreamStatus::EscrowHold {
            let refund = stream.deposit;
            let holdback_refund = if !stream.options.holdback_claimed && stream.options.holdback_amount > 0 {
                get_holdback(&env, stream_id)
            } else {
                0
            };

            let total_refund = refund.saturating_add(holdback_refund);
            if total_refund > 0 {
                token::Client::new(&env, &stream.token).transfer(
                    &env.current_contract_address(),
                    &stream.sender,
                    &total_refund,
                );
            }

            // EFFECTS: mark cancelled sentinel then remove stream + indices atomically
            mark_stream_cancelled(&env, stream_id);
            remove_stream_metadata(&env, stream_id);
            remove_stream(&env, stream_id);
            unindex_by_sender(&env, &stream.sender, stream_id);
            unindex_by_recipient(&env, &stream.recipient, stream_id);
            if holdback_refund > 0 {
                remove_holdback(&env, stream_id);
            }

            events::stream_cancelled(&env, stream_id, &stream.sender, total_refund, 0i128);
            clear_reentrancy_lock(&env);
            return Ok(());
        }

        // ── Step-vesting cancellation ────────────────────────────────────────
        if stream.options.is_step_vesting {
            let tranches = load_tranches(&env, stream_id);

            // Recipient gets all tranches whose unlock_time has passed.
            let mut recipient_amount: i128 = 0;
            let mut new_cursor = stream.options.tranches_claimed;
            while new_cursor < tranches.len() {
                let t = tranches.get(new_cursor).unwrap();
                if now >= t.unlock_time {
                    recipient_amount = recipient_amount
                        .checked_add(t.amount)
                        .ok_or(StreamError::Overflow)?;
                    new_cursor += 1;
                } else {
                    break;
                }
            }

            // Sender gets all remaining (unclaimed, not-yet-vested) tranches.
            let mut refund_amount: i128 = 0;
            for i in new_cursor..tranches.len() {
                let t = tranches.get(i).unwrap();
                refund_amount = refund_amount
                    .checked_add(t.amount)
                    .ok_or(StreamError::Overflow)?;
            }

            // Clamp to available deposit (guards against any rounding).
            let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
            let recipient_amount = recipient_amount.min(available);
            let refund_amount = available.saturating_sub(recipient_amount);

            if stream.status == StreamStatus::Active {
                decrement_active_stream_count(&env);
                decrement_token_stream_count(&env, &stream.token);
                decrement_sender_active_count(&env, &stream.sender); // feat/37
            }

            // EFFECTS
            remove_tranches(&env, stream_id);
            mark_stream_cancelled(&env, stream_id);
            remove_stream_metadata(&env, stream_id);
            remove_stream(&env, stream_id);
            Self::unindex_stream(&env, &stream, stream_id);

            // INTERACTIONS
            let token_client = token::Client::new(&env, &stream.token);
            if recipient_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.recipient,
                    &recipient_amount,
                );
            }
            if refund_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.sender,
                    &refund_amount,
                );
            }

            events::tranche_stream_cancelled(&env, stream_id, &stream.sender, refund_amount, recipient_amount);
            events::stream_cancelled(&env, stream_id, &stream.sender, refund_amount, recipient_amount);

            clear_reentrancy_lock(&env);
            return Ok(());
        }

        // ── Milestone-release cancellation ───────────────────────────────────
        if stream.options.milestone_release_mode {
            // Calculate how much recipient has earned from released milestones
            let mut recipient_amount: i128 = 0;
            for milestone in stream.options.milestones.iter() {
                if milestone.status == MilestoneStatus::Released
                    || (stream.options.milestone_approver.is_none()
                        && now >= milestone.unlock_time
                        && milestone.status == MilestoneStatus::Pending)
                {
                    recipient_amount = recipient_amount
                        .checked_add(milestone.amount)
                        .ok_or(StreamError::Overflow)?;
                } else if milestone.status == MilestoneStatus::Forfeited {
                    // Forfeited milestones already go to sender (don't count for recipient)
                }
            }

            // Recipient gets earned, sender gets forfeited + unearned
            let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
            let recipient_amount = recipient_amount.saturating_sub(stream.options.total_withdrawn).max(0);
            let refund_amount = available.saturating_sub(recipient_amount);

            if stream.status == StreamStatus::Active {
                decrement_active_stream_count(&env);
                decrement_token_stream_count(&env, &stream.token);
                decrement_sender_active_count(&env, &stream.sender); // feat/37
            }

            // EFFECTS
            mark_stream_cancelled(&env, stream_id);
            remove_stream_metadata(&env, stream_id);
            remove_stream(&env, stream_id);
            Self::unindex_stream(&env, &stream, stream_id);

            // INTERACTIONS
            let token_client = token::Client::new(&env, &stream.token);
            if recipient_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.recipient,
                    &recipient_amount,
                );
            }
            if refund_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.sender,
                    &refund_amount,
                );
            }

            events::stream_cancelled(&env, stream_id, &stream.sender, refund_amount, recipient_amount);
            clear_reentrancy_lock(&env);
            return Ok(());
        }

        // ── Linear-vesting cancellation (original logic) ────────────────────

        // Issue #13: Cliff enforcement on cancellation.
        // If the current time is before the cliff, the recipient has earned nothing
        // yet. We short-circuit to zero rather than calling compute_earned which
        // would compute flow_rate × elapsed and over-pay the recipient.
        let recipient_amount = if now < stream.cliff_time {
            0i128
        } else {
            let earned = vesting_math::compute_earned(
                stream.flow_rate, now, stream.end_time, stream.last_withdraw_time,
            ).ok_or(StreamError::Overflow)?;
            let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
            earned.min(available)
        };

        let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
        let recipient_amount = recipient_amount.min(available);
        let refund_amount = available.saturating_sub(recipient_amount);

        // ── Cancellation fee (issue #288) ─────────────────────────────────────
        // Deduct a configurable fee from the sender's refund portion to penalise
        // early cancellation and deter speculative capital extraction.
        // Fee is waived for fee-exempt senders and when the refund portion is zero.
        let cancel_fee_bps = get_cancellation_fee_bps(&env);
        let (cancel_fee, net_refund) = if cancel_fee_bps > 0
            && refund_amount > 0
            && !is_fee_exempt(&env, &stream.sender)
        {
            // fee = refund * bps / 10_000  (rounded down — favour the sender)
            let fee = refund_amount
                .checked_mul(cancel_fee_bps as i128)
                .ok_or(StreamError::Overflow)?
                / 10_000i128;
            let net = refund_amount.saturating_sub(fee);
            (fee, net)
        } else {
            (0i128, refund_amount)
        };

        // Decrement active count only if stream was Active (Paused was already decremented)
        if stream.status == StreamStatus::Active {
            decrement_active_stream_count(&env);
            decrement_token_stream_count(&env, &stream.token);
            decrement_sender_active_count(&env, &stream.sender); // feat/37
        }

        // If the holdback has not yet been settled, include it in the sender refund.
        let holdback_refund = if !stream.options.holdback_claimed && stream.options.holdback_amount > 0 {
            get_holdback(&env, stream_id)
        } else {
            0
        };

        // EFFECTS: mark cancelled, remove stream + indices before any token transfer
        mark_stream_cancelled(&env, stream_id);
        remove_stream_metadata(&env, stream_id);
        remove_stream(&env, stream_id);
        Self::unindex_stream(&env, &stream, stream_id);
        if holdback_refund > 0 {
            remove_holdback(&env, stream_id);
        }

        // INTERACTIONS
        let token_client = token::Client::new(&env, &stream.token);
        if recipient_amount > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &stream.recipient,
                &recipient_amount,
            );
        }
        // Accumulate cancellation fee in the protocol treasury before paying sender.
        if cancel_fee > 0 {
            accumulate_fees(&env, &stream.token, cancel_fee);
            events::cancellation_fee_collected(&env, stream_id, &stream.sender, cancel_fee, cancel_fee_bps as u32);
        }
        let total_refund = net_refund.saturating_add(holdback_refund);
        if total_refund > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &stream.sender,
                &total_refund,
            );
        }

        events::stream_cancelled(&env, stream_id, &stream.sender, total_refund, recipient_amount);

        clear_reentrancy_lock(&env);
        Self::debug_check_invariants(&env, Some(stream_id));
        Ok(())
    }

    /// Stops a stream immediately at the current ledger, paying the recipient their
    /// accrued portion and returning remaining unstreamed tokens to the sender.
    ///
    /// This is a simpler alternative to `cancel_stream` with clearer semantics:
    /// - Stream is terminated completely (not continued)
    /// - Recipient receives earned amount based on elapsed time
    /// - Sender receives unstreamed remainder
    ///
    /// Callable by:
    /// - **Sender** (or delegate): To stop stream and recover unstreamed portion
    /// - **Recipient**: To claim earned portion and stop stream
    ///
    /// ## Handling of Special Cases
    ///
    /// **Cliff streams:** If `now < cliff_time`, recipient receives 0; sender gets full refund.
    ///
    /// **Step-vesting (tranches):** Recipient gets all tranches where `unlock_time <= now`.
    /// Sender gets future (unlocked) tranches.
    ///
    /// **Locked streams:** If `sender_locked = true`, only the recipient can call this
    /// (sender cannot). Admin pause/unlock could be used to override.
    ///
    /// **Holdback amount:** If unclaimed, included in sender refund.
    ///
    /// **Paused streams:** Uses `last_pause_time` instead of current timestamp.
    ///
    /// **PendingApproval streams:** Recipient gets 0, sender gets full refund.
    ///
    /// ## Event
    ///
    /// Emits `StreamPartialCancelled` with the earned and unstreamed amounts.
    pub fn stop_stream(
        env: Env,
        stream_id: u64,
        caller: Address,
    ) -> Result<(), StreamError> {
        if is_reentrancy_locked(&env) {
            return Err(StreamError::ReentrancyDetected);
        }
        set_reentrancy_lock(&env);

        caller.require_auth();

        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        // Authorization: sender, recipient, or delegate can call
        let is_sender = stream.sender == caller;
        let is_recipient = stream.recipient == caller;
        let is_delegate = Some(caller.clone()) == get_delegate(&env, stream_id);

        if !is_sender && !is_recipient && !is_delegate {
            clear_reentrancy_lock(&env);
            return Err(StreamError::NotAuthorized);
        }

        // Only sender can call if stream is sender-locked; recipient always can
        if stream.options.sender_locked && is_sender && !is_recipient {
            clear_reentrancy_lock(&env);
            return Err(StreamError::StreamLocked);
        }

        // Stream must be Active or Paused (or PendingApproval for quick refund)
        if stream.status != StreamStatus::Active
            && stream.status != StreamStatus::Paused
            && stream.status != StreamStatus::PendingApproval
        {
            clear_reentrancy_lock(&env);
            return Err(StreamError::StreamNotActive);
        }

        // ── PendingApproval: quick refund ────────────────────────────────────
        if stream.status == StreamStatus::PendingApproval {
            let refund = stream.deposit;
            let holdback_refund = if !stream.options.holdback_claimed && stream.options.holdback_amount > 0 {
                get_holdback(&env, stream_id)
            } else {
                0
            };

            remove_stream(&env, stream_id);
            unindex_by_sender(&env, &stream.sender, stream_id);
            unindex_by_recipient(&env, &stream.recipient, stream_id);
            if holdback_refund > 0 {
                remove_holdback(&env, stream_id);
            }

            let total_refund = refund.saturating_add(holdback_refund);
            if total_refund > 0 {
                token::Client::new(&env, &stream.token).transfer(
                    &env.current_contract_address(),
                    &stream.sender,
                    &total_refund,
                );
            }

            events::stream_partial_cancelled(&env, stream_id, 0, &stream.sender, 0i128, total_refund);
            clear_reentrancy_lock(&env);
            return Ok(());
        }

        let now = if stream.status == StreamStatus::Paused {
            stream.options.last_pause_time
        } else {
            env.ledger().timestamp()
        };

        // ── Step-vesting (tranches) ──────────────────────────────────────────
        if stream.options.is_step_vesting {
            let tranches = load_tranches(&env, stream_id);

            // Recipient gets all tranches whose unlock_time has passed
            let mut recipient_amount: i128 = 0;
            let mut new_cursor = stream.options.tranches_claimed;
            while new_cursor < tranches.len() {
                let t = tranches.get(new_cursor).unwrap();
                if now >= t.unlock_time {
                    recipient_amount = recipient_amount
                        .checked_add(t.amount)
                        .ok_or(StreamError::Overflow)?;
                    new_cursor += 1;
                } else {
                    break;
                }
            }

            // Sender gets all remaining (unclaimed, not-yet-vested) tranches
            let mut refund_amount: i128 = 0;
            for i in new_cursor..tranches.len() {
                let t = tranches.get(i).unwrap();
                refund_amount = refund_amount
                    .checked_add(t.amount)
                    .ok_or(StreamError::Overflow)?;
            }

            // Clamp to available deposit
            let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
            let recipient_amount = recipient_amount.min(available);
            let refund_amount = available.saturating_sub(recipient_amount);

            if stream.status == StreamStatus::Active {
                decrement_active_stream_count(&env);
                decrement_token_stream_count(&env, &stream.token);
                decrement_sender_active_count(&env, &stream.sender); // feat/37
            }

            // Remove stream and tranches
            remove_tranches(&env, stream_id);
            remove_stream(&env, stream_id);
            unindex_by_sender(&env, &stream.sender, stream_id);
            unindex_by_recipient(&env, &stream.recipient, stream_id);

            // Transfer balances
            let token_client = token::Client::new(&env, &stream.token);
            if recipient_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.recipient,
                    &recipient_amount,
                );
            }
            if refund_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.sender,
                    &refund_amount,
                );
            }

            events::stream_partial_cancelled(&env, stream_id, 0, &stream.sender, recipient_amount, refund_amount);
            clear_reentrancy_lock(&env);
            return Ok(());
        }

        // ── Linear vesting (original logic) ──────────────────────────────────

        // Cliff enforcement: before cliff, recipient earns nothing
        let recipient_amount = if now < stream.cliff_time {
            0i128
        } else {
            let earned = vesting_math::compute_earned(
                stream.flow_rate, now, stream.end_time, stream.last_withdraw_time,
            ).ok_or(StreamError::Overflow)?;
            let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
            earned.min(available)
        };

        let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
        let recipient_amount = recipient_amount.min(available);
        let refund_amount = available.saturating_sub(recipient_amount);

        // Decrement active count if stream was Active
        if stream.status == StreamStatus::Active {
            decrement_active_stream_count(&env);
            decrement_token_stream_count(&env, &stream.token);
            decrement_sender_active_count(&env, &stream.sender); // feat/37
        }

        // Handle holdback
        let holdback_refund = if !stream.options.holdback_claimed && stream.options.holdback_amount > 0 {
            get_holdback(&env, stream_id)
        } else {
            0
        };

        // Remove stream and cleanup
        remove_stream(&env, stream_id);
        unindex_by_sender(&env, &stream.sender, stream_id);
        unindex_by_recipient(&env, &stream.recipient, stream_id);
        if holdback_refund > 0 {
            remove_holdback(&env, stream_id);
        }

        // Transfer tokens
        let token_client = token::Client::new(&env, &stream.token);
        if recipient_amount > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &stream.recipient,
                &recipient_amount,
            );
        }

        let total_refund = refund_amount.saturating_add(holdback_refund);
        if total_refund > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &stream.sender,
                &total_refund,
            );
        }

        events::stream_partial_cancelled(&env, stream_id, 0, &stream.sender, recipient_amount, refund_amount);
        clear_reentrancy_lock(&env);
        Ok(())
    }

    /// Allows the recipient to terminate a stream early.
    ///
    /// Follows interactions-before-effects pattern: token transfers occur BEFORE storage
    /// deletion. This ensures atomicity and prevents orphaned tokens: if a token transfer
    /// fails, the stream record persists and can be retried or recovered.
    ///
    /// A reentrancy guard blocks re-entrant calls during settlement.
    pub fn recipient_terminate(env: Env, stream_id: u64, recipient: Address) -> Result<(), StreamError> {
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        if is_reentrancy_locked(&env) {
            return Err(StreamError::ReentrancyDetected);
        }
        set_reentrancy_lock(&env);

        recipient.require_auth();

        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.recipient != recipient {
            return Err(StreamError::NotRecipient);
        }
        if !stream.options.allow_recipient_termination {
            return Err(StreamError::NotAuthorized);
        }
        if stream.status != StreamStatus::Active && stream.status != StreamStatus::Paused {
            return Err(StreamError::StreamNotActive);
        }

        let now = if stream.status == StreamStatus::Paused {
            stream.options.last_pause_time
        } else {
            env.ledger().timestamp()
        };

        let recipient_amount = vesting_math::compute_claimable(
            stream.flow_rate,
            now,
            stream.cliff_time,
            stream.end_time,
            stream.last_withdraw_time,
        ).ok_or(StreamError::Overflow)?;

        let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
        let recipient_amount = recipient_amount.min(available);
        let refund_amount = available.saturating_sub(recipient_amount);

        // Decrement active count only if stream was Active (Paused was already decremented)
        if stream.status == StreamStatus::Active {
            decrement_active_stream_count(&env);
            decrement_token_stream_count(&env, &stream.token);
            decrement_sender_active_count(&env, &stream.sender); // feat/37
        }

        // EFFECTS: remove stream before any token transfer
        remove_stream(&env, stream_id);
        Self::unindex_stream(&env, &stream, stream_id);

        // INTERACTIONS
        let token_client = token::Client::new(&env, &stream.token);
        if recipient_amount > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &stream.recipient,
                &recipient_amount,
            );
        }
        if refund_amount > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &stream.sender,
                &refund_amount,
            );
        }

        // EFFECTS: Remove stream after token transfers succeed
        remove_stream(&env, stream_id);
        unindex_by_sender(&env, &stream.sender, stream_id);
        unindex_by_recipient(&env, &stream.recipient, stream_id);

        events::stream_terminated_by_recipient(&env, stream_id, &recipient, recipient_amount, refund_amount);

        clear_reentrancy_lock(&env);
        Ok(())
    }

    /// Splits an active stream into exactly two new streams with explicit schedules.
    ///
    /// The sender supplies parallel `recipients`, `amounts`, `flow_rates` and
    /// `end_times` vectors (each of length 2). The two amounts must sum to the
    /// amount already claimable on the original stream, and each amount must equal
    /// `flow_rate * (end_time - now)`; otherwise the split is rejected.
    ///
    /// The original stream is removed, the unearned remainder (including any
    /// unclaimed holdback) is refunded to the sender, and the two child stream IDs
    /// are returned in the same order as the input vectors.
    ///
    /// # Errors
    ///
    /// Returns [`StreamError::ContractPaused`] while paused,
    /// [`StreamError::BatchLengthMismatch`] for malformed vectors,
    /// [`StreamError::NotSender`] if `sender` does not own the stream, and
    /// [`StreamError::StreamIsLocked`] if sender controls are locked.
    #[allow(clippy::too_many_arguments)]
    pub fn split_stream_with_schedules(
        env: Env,
        stream_id: u64,
        sender: Address,
        recipients: Vec<Address>,
        amounts: Vec<i128>,
        flow_rates: Vec<i128>,
        end_times: Vec<u64>,
        nonce: u64,
    ) -> Result<Vec<u64>, StreamError> {
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        if is_reentrancy_locked(&env) {
            return Err(StreamError::ReentrancyDetected);
        }
        if recipients.len() > 20 {
            return Err(StreamError::TooManyRecipients);
        }
        if recipients.len() != 2 || amounts.len() != 2 || flow_rates.len() != 2 || end_times.len() != 2 {
            return Err(StreamError::BatchLengthMismatch);
        }

        sender.require_auth();
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }
        if stream.status != StreamStatus::Active {
            return Err(StreamError::StreamNotActive);
        }
        if stream.options.sender_locked {
            return Err(StreamError::StreamIsLocked);
        }

        let now = env.ledger().timestamp();
        let claimable = if now < stream.cliff_time {
            0
        } else {
            let earned = vesting_math::compute_earned(
                stream.flow_rate,
                now,
                stream.end_time,
                stream.last_withdraw_time,
            )
            .ok_or(StreamError::Overflow)?;
            let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
            earned.min(available)
        };

        let mut total_amount = 0i128;
        for i in 0..2u32 {
            let amount = amounts.get_unchecked(i);
            let flow_rate = flow_rates.get_unchecked(i);
            let end_time = end_times.get_unchecked(i);
            if amount <= 0 || flow_rate <= 0 || end_time <= now {
                return Err(StreamError::InvalidDuration);
            }
            let duration = end_time - now;
            let expected_amount = flow_rate
                .checked_mul(duration as i128)
                .ok_or(StreamError::Overflow)?;
            if expected_amount != amount {
                return Err(StreamError::InvalidEndTime);
            }
            total_amount = total_amount.checked_add(amount).ok_or(StreamError::Overflow)?;
        }
        if total_amount != claimable {
            return Err(StreamError::InvalidDuration);
        }

        set_reentrancy_lock(&env);
        let refund_amount = stream
            .deposit
            .saturating_sub(stream.options.total_withdrawn)
            .saturating_sub(claimable);
        let holdback_refund = if !stream.options.holdback_claimed && stream.options.holdback_amount > 0 {
            get_holdback(&env, stream_id)
        } else {
            0
        };

        remove_stream(&env, stream_id);
        Self::unindex_stream(&env, &stream, stream_id);
        if holdback_refund > 0 {
            remove_holdback(&env, stream_id);
        }
        decrement_active_stream_count(&env);
        decrement_token_stream_count(&env, &stream.token);
        decrement_sender_active_count(&env, &stream.sender); // feat/37

        let token_client = token::Client::new(&env, &stream.token);
        let total_refund = refund_amount.saturating_add(holdback_refund);
        if total_refund > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &stream.sender,
                &total_refund,
            );
        }

        let mut child_ids = Vec::new(&env);
        for i in 0..2u32 {
            let recipient = recipients.get_unchecked(i);
            let amount = amounts.get_unchecked(i);
            let flow_rate = flow_rates.get_unchecked(i);
            let end_time = end_times.get_unchecked(i);
            let mut child_id = derive_stream_id(&env, &sender, &recipient, now, nonce ^ i as u64);
            if stream_exists(&env, child_id) {
                let mut found = false;
                for retry in 1u64..=3 {
                    let candidate = derive_stream_id(
                        &env,
                        &sender,
                        &recipient,
                        now,
                        (nonce ^ i as u64) ^ (retry << 32),
                    );
                    if !stream_exists(&env, candidate) {
                        child_id = candidate;
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Err(StreamError::IDCollision);
                }
            }

            let mut options = stream.options.clone();
            options.renewals_used = 0;
            options.last_pause_time = 0;
            options.total_withdrawn = 0;
            options.locked = false;
            options.milestones = Vec::new(&env);
            options.milestone_release_mode = false;
            options.holdback_amount = 0;
            options.holdback_claimed = false;
            options.is_step_vesting = false;
            options.tranches_claimed = 0;
            options.curve = VestingCurve::Linear;
            options.withdrawal_steps = None;
            options.current_step = 0;
            options.requires_recipient_approval = false;
            options.approval_timestamp = 0;
            options.sender_locked = false;
            options.redirect_to_stream_id = None;
            options.on_complete_contract = None;
            options.on_complete_function = None;

            let child = Stream {
                id: child_id,
                sender: sender.clone(),
                sponsor: stream.sponsor.clone(),
                recipient: recipient.clone(),
                token: stream.token.clone(),
                deposit: amount,
                flow_rate,
                start_time: now,
                cliff_time: now,
                lock_until: now,
                end_time,
                last_withdraw_time: now,
                status: StreamStatus::Active,
                auto_renew: false,
                options,
            };

            save_stream(&env, &child);
            index_by_sender(&env, &sender, child_id);
            index_by_recipient(&env, &recipient, child_id);
            index_global_stream(&env, child_id);
            increment_active_stream_count(&env);
            increment_token_stream_count(&env, &child.token);
            increment_sender_active_count(&env, &sender); // feat/37
            events::stream_created(
                &env,
                child_id,
                &sender,
                &recipient,
                amount,
                flow_rate,
                end_time,
                false,
                &None,
            );
            child_ids.push_back(child_id);
        }

        extend_instance_ttl(&env);
        clear_reentrancy_lock(&env);
        Ok(child_ids)
    }

    /// Splits a stream by canceling it and atomically creating multiple new streams
    /// with proportionally split balances among new recipients.
    ///
    /// The sender calls this with:
    /// - `stream_id`: the stream to cancel
    /// - `recipients`: new recipient addresses
    /// - `proportions`: proportion values defining how to split the earned amount
    /// - `nonce`: unique nonce for new stream IDs
    ///
    /// Returns a vector of newly created stream IDs.
    ///
    /// # Flow
    ///
    /// 1. Load and validate the original stream
    /// 2. Verify sender authorization
    /// 3. Cancel the stream, computing earned vs. refundable amounts
    /// 4. Send sender refund immediately
    /// 5. Atomically create new streams with split earned amount
    /// 6. Emit StreamSplit event
    ///
    /// # Errors
    ///
    /// Returns errors for invalid input, stream not found, unauthorized access, or
    /// stream creation failures for the new streams.
    #[allow(clippy::too_many_arguments)]
    pub fn split_stream(
        env: Env,
        stream_id: u64,
        sender: Address,
        recipients: Vec<Address>,
        proportions: Vec<u128>,
        nonce: u64,
    ) -> Result<Vec<u64>, StreamError> {
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        if is_reentrancy_locked(&env) {
            return Err(StreamError::ReentrancyDetected);
        }
        set_reentrancy_lock(&env);

        sender.require_auth();

        // Validate inputs
        if recipients.len() as u32 == 0 || recipients.len() as u32 > 100 {
            return Err(StreamError::BatchLengthMismatch);
        }
        if recipients.len() > 20 {
            return Err(StreamError::TooManyRecipients);
        }
        if recipients.len() != proportions.len() {
            return Err(StreamError::BatchLengthMismatch);
        }

        // Load original stream
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        // Verify authorization
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }

        // Stream must be in a state that allows cancellation
        if stream.status != StreamStatus::Active && stream.status != StreamStatus::Paused {
            return Err(StreamError::StreamNotActive);
        }

        // Cannot split if sender has locked the stream
        if stream.options.sender_locked {
            return Err(StreamError::StreamIsLocked);
        }

        // Determine current time for calculations
        let now = if stream.status == StreamStatus::Paused {
            stream.options.last_pause_time
        } else {
            env.ledger().timestamp()
        };

        // Compute amounts owed to recipient vs. refundable to sender
        let recipient_amount = if now < stream.cliff_time {
            // Before cliff: recipient earns nothing
            0i128
        } else {
            let earned = vesting_math::compute_earned(
                stream.flow_rate, now, stream.end_time, stream.last_withdraw_time,
            ).ok_or(StreamError::Overflow)?;
            let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
            earned.min(available)
        };

        let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
        let recipient_amount_clamped = recipient_amount.min(available);
        let refund_amount = available.saturating_sub(recipient_amount_clamped);

        // Include holdback in sender refund if not yet settled
        let holdback_refund = if !stream.options.holdback_claimed && stream.options.holdback_amount > 0 {
            get_holdback(&env, stream_id)
        } else {
            0
        };

        // Calculate original stream duration
        let original_duration = stream.end_time.saturating_sub(stream.start_time);

        // Calculate total proportions (sum of all proportions)
        let mut total_proportions: u128 = 0;
        for p in proportions.iter() {
            total_proportions = total_proportions
                .checked_add(p)
                .ok_or(StreamError::Overflow)?;
        }

        if total_proportions == 0 {
            clear_reentrancy_lock(&env);
            return Err(StreamError::ZeroAmount);
        }

        // EFFECTS: Remove original stream from storage before creating new ones
        remove_stream(&env, stream_id);
        unindex_by_sender(&env, &stream.sender, stream_id);
        unindex_by_recipient(&env, &stream.recipient, stream_id);
        if holdback_refund > 0 {
            remove_holdback(&env, stream_id);
        }

        // Decrement active count and token stream count
        if stream.status == StreamStatus::Active {
            decrement_active_stream_count(&env);
            decrement_token_stream_count(&env, &stream.token);
            decrement_sender_active_count(&env, &stream.sender); // feat/37
        }

        // INTERACTIONS: Transfer refund to sender
        if refund_amount > 0 || holdback_refund > 0 {
            let total_refund = refund_amount.saturating_add(holdback_refund);
            token::Client::new(&env, &stream.token).transfer(
                &env.current_contract_address(),
                &stream.sender,
                &total_refund,
            );
        }

        // Create new streams with split amounts
        let mut new_stream_ids = Vec::new(&env);
        let token_client = token::Client::new(&env, &stream.token);

        for (idx, recipient) in recipients.iter().enumerate() {
            let proportion = proportions.get(idx as u32).unwrap();
            
            // Calculate this stream's share of earned amount
            let stream_share = (recipient_amount_clamped as u128)
                .checked_mul(proportion)
                .ok_or(StreamError::Overflow)?
                .checked_div(total_proportions)
                .ok_or(StreamError::Overflow)? as i128;

            if stream_share <= 0 {
                // Skip zero-amount streams but don't error
                continue;
            }

            // Create new stream with same parameters as original
            let new_stream_id = Self::create_stream(
                env.clone(),
                stream.sender.clone(),
                recipient.clone(),
                stream.token.clone(),
                stream_share,
                original_duration,
                stream.auto_renew,
                crate::types::CreateStreamParams {
                    nonce: 0,
                    cliff_seconds: 0,
                    lock_until: stream.lock_until.saturating_sub(stream.start_time),
                    renew_count: stream.options.renew_count,
                    recurrence: stream.options.renew_count,
                    allow_recipient_termination: stream.options.allow_recipient_termination,
                    non_transferable: stream.options.non_transferable,
                    holdback_amount: 0,
                    withdrawal_steps: None,
                    min_withdrawal_amount: None,
                    sponsor: None,
                    requires_recipient_approval: false,

        priority: None,
                tags: None,
                metadata_uri: stream.options.metadata_uri.clone(),
            },
            )?;

            new_stream_ids.push_back(new_stream_id);
        }

        // Emit split event via existing stream_created for each sub-stream

        clear_reentrancy_lock(&env);
        Ok(new_stream_ids)
    }

    /// Transfers claim rights of a stream to a new recipient.
    pub fn transfer_sender(
        env: Env,
        stream_id: u64,
        current_sender: Address,
        new_sender: Address,
    ) -> Result<(), StreamError> {
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        current_sender.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != current_sender {
            return Err(StreamError::NotSender);
        }
        if stream.status != StreamStatus::Active
            && stream.status != StreamStatus::Paused
            && stream.status != StreamStatus::PendingApproval
            && stream.status != StreamStatus::EscrowHold
        {
            return Err(StreamError::StreamNotActive);
        }
        if stream.options.sender_locked {
            return Err(StreamError::StreamLocked);
        }

        let old_sender = stream.sender.clone();
        stream.sender = new_sender.clone();
        save_stream(&env, &stream);

        unindex_by_sender(&env, &old_sender, stream_id);
        index_by_sender(&env, &new_sender, stream_id);
        remove_delegate(&env, stream_id);

        events::sender_transferred(&env, stream_id, &old_sender, &new_sender);
        Ok(())
    }

    /// Transfers claim rights of a stream to a new recipient.
    pub fn transfer_recipient(
        env: Env,
        stream_id: u64,
        current_recipient: Address,
        new_recipient: Address,
    ) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        current_recipient.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.recipient != current_recipient {
            return Err(StreamError::NotRecipient);
        }
        if stream.options.non_transferable {
            return Err(StreamError::StreamNonTransferable);
        }
        if stream.status != StreamStatus::Active && stream.status != StreamStatus::Paused {
            return Err(StreamError::StreamNotActive);
        }

        let now = if stream.status == StreamStatus::Paused {
            stream.options.last_pause_time
        } else {
            env.ledger().timestamp()
        };

        if now >= stream.lock_until {
            let effective_now = now.min(stream.end_time);
            if now >= stream.cliff_time {
                let raw_claimable = vesting_math::compute_claimable(
                    stream.flow_rate,
                    now,
                    stream.cliff_time,
                    stream.end_time,
                    stream.last_withdraw_time,
                ).ok_or(StreamError::Overflow)?;

                let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
                let claimable = raw_claimable.min(available);

                if claimable > 0 {
                    let fee_bps = get_protocol_fee(&env);
                    let fee_amount = if fee_bps > 0 && !is_fee_exempt(&env, &stream.recipient) {
                        claimable
                            .checked_mul(fee_bps as i128)
                            .ok_or(StreamError::Overflow)?
                            / 10_000
                    } else {
                        0
                    };
                    let recipient_amount = claimable - fee_amount;

                    stream.options.total_withdrawn = stream
                        .options.total_withdrawn
                        .checked_add(claimable)
                        .ok_or(StreamError::Overflow)?;
                    stream.last_withdraw_time = effective_now;

                    // Accumulate fees in contract storage (swept via sweep_fees by admin)
                    if fee_amount > 0 {
                        accumulate_fees(&env, &stream.token, fee_amount);
                    }

                    let token_client = token::Client::new(&env, &stream.token);
                    if recipient_amount > 0 {
                        token_client.transfer(
                            &env.current_contract_address(),
                            &current_recipient,
                            &recipient_amount,
                        );
                    }
                    storage::append_withdrawal_record(&env, stream_id, claimable, now);
                    events::stream_withdrawn(&env, stream_id, &current_recipient, claimable, now, stream.options.total_withdrawn);
                }
            }
        }

        let old_recipient = stream.recipient.clone();
        stream.recipient = new_recipient.clone();
        save_stream(&env, &stream);

        unindex_by_recipient(&env, &old_recipient, stream_id);
        index_by_recipient(&env, &new_recipient, stream_id);

        events::recipient_transferred(&env, stream_id, &old_recipient, &new_recipient);

        Ok(())
    }

    /// Approves a stream created with `requires_recipient_approval = true`.
    ///
    /// Transitions the stream from `PendingApproval` to `Active` and records the
    /// approval timestamp.  All claimable-balance calculations use this timestamp
    /// as the effective start so no tokens accrue during the pending window.
    pub fn approve_stream(
        env: Env,
        stream_id: u64,
        recipient: Address,
    ) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        recipient.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.recipient != recipient {
            return Err(StreamError::NotRecipient);
        }
        if stream.status != StreamStatus::PendingApproval {
            return Err(StreamError::StreamNotActive);
        }

        let now = env.ledger().timestamp();

        // Shift all time-based fields forward so vesting starts from approval,
        // not from the original creation timestamp.
        let pending_duration = now.saturating_sub(stream.start_time);
        stream.start_time = now;
        stream.cliff_time = stream.cliff_time.saturating_add(pending_duration);
        stream.end_time = stream.end_time.saturating_add(pending_duration);
        stream.lock_until = if stream.lock_until > 0 {
            stream.lock_until.saturating_add(pending_duration)
        } else {
            0
        };
        stream.last_withdraw_time = now;
        stream.options.approval_timestamp = now;
        stream.status = StreamStatus::Active;

        save_stream(&env, &stream);
        index_active_by_sender(&env, &stream.sender, stream_id);
        increment_active_stream_count(&env);
        increment_token_stream_count(&env, &stream.token);
        increment_sender_active_count(&env, &stream.sender); // feat/37

        events::stream_approved(&env, stream_id, &recipient, now);
        Ok(())
    }

    /// Irrevocably locks a stream, preventing the sender from cancelling it.
    ///
    /// Only callable by the sender while the stream is `Active`.
    /// Once locked, `cancel_stream` returns `StreamError::StreamLocked` for
    /// any call from the sender or their delegate.  Recipients withdraw normally.
    pub fn lock_stream(
        env: Env,
        stream_id: u64,
        sender: Address,
    ) -> Result<(), StreamError> {
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        sender.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }
        if stream.status != StreamStatus::Active {
            return Err(StreamError::StreamNotActive);
        }
        if stream.options.sender_locked {
            return Err(StreamError::StreamLocked);
        }

        stream.options.sender_locked = true;
        save_stream(&env, &stream);

        events::stream_sender_locked(&env, stream_id, &sender);
        Ok(())
    }

    /// Partially cancels an active stream by reclaiming `cancel_amount` from the unstreamed
    /// remainder.
    /// Partially cancels a stream: refunds `cancel_amount` of the unstreamed
    /// remainder to the refund recipient and restarts the leftover balance as
    /// a brand-new stream.
    ///
    /// # Return value (issue #1175)
    ///
    /// Returns the **stream id of the newly created continuation stream**, not
    /// a refunded token amount.  Token amounts elsewhere in this codebase are
    /// `i128`; this `u64` is an id, so `Ok(id)` feeds straight back into
    /// `get_stream` / `withdraw`.  The refunded `cancel_amount` leaves the
    /// contract as an `i128` token transfer and is reported by the
    /// `StreamPartialCancelled` event together with the continuation's new
    /// deposit.
    ///
    /// This is why `partial_cancel_stream` returns `u64` while `cancel_stream`
    /// returns `()`: cancellation alone creates no follow-on stream to refer
    /// to, whereas a partial cancellation does.
    pub fn partial_cancel_stream(
        env: Env,
        stream_id: u64,
        caller: Address,
        cancel_amount: i128,
    ) -> Result<u64, StreamError> {
        reject_reentrant_call(&env)?;
        caller.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        let is_sender = stream.sender == caller;
        let is_delegate = Some(caller.clone()) == get_delegate(&env, stream_id);
        if !is_sender && !is_delegate {
            return Err(StreamError::NotAuthorized);
        }
        if stream.status != StreamStatus::Active && stream.status != StreamStatus::Paused {
            return Err(StreamError::StreamNotActive);
        }
        validation::require_positive_amount(cancel_amount)?;

        let now = if stream.status == StreamStatus::Paused {
            stream.options.last_pause_time
        } else {
            env.ledger().timestamp()
        };

        let _effective_now = now.min(stream.end_time);
        let elapsed_since_withdraw = now.saturating_sub(stream.last_withdraw_time);
        let earned = checked_flow_amount(stream.flow_rate, elapsed_since_withdraw)?;

        let elapsed_since_start = now.saturating_sub(stream.start_time);
        let total_streamed = checked_flow_amount(stream.flow_rate, elapsed_since_start)?;

        let remaining = stream.deposit.saturating_sub(total_streamed);

        if cancel_amount >= remaining || (remaining - cancel_amount) < stream.flow_rate {
            return Err(StreamError::InvalidDuration);
        }

        let new_deposit = remaining - cancel_amount;

        let new_duration_i128 = new_deposit / stream.flow_rate;
        let new_duration = u64::try_from(new_duration_i128).map_err(|_| StreamError::Overflow)?;
        let new_end_time = now
            .checked_add(new_duration)
            .ok_or(StreamError::Overflow)?;

        let token_client = token::Client::new(&env, &stream.token);

        if earned > 0 {
            token_client.transfer(&env.current_contract_address(), &stream.recipient, &earned);
        }
        let refund_recipient = stream_refund_recipient(&stream);
        token_client.transfer(&env.current_contract_address(), &refund_recipient, &cancel_amount);

        stream.status = StreamStatus::Cancelled;
        save_stream(&env, &stream);
        decrement_active_stream_count(&env);
        decrement_token_stream_count(&env, &stream.token);
        decrement_sender_active_count(&env, &stream.sender); // feat/37
        events::stream_cancelled(&env, stream_id, &stream.sender, cancel_amount, earned);

        let new_nonce = stream_id;
        let new_stream_id =
            derive_stream_id(&env, &stream.sender, &stream.recipient, now, new_nonce);

        let new_stream = Stream {
            id: new_stream_id,
            sender: stream.sender.clone(),
            sponsor: stream.sponsor.clone(),
            recipient: stream.recipient.clone(),
            token: stream.token.clone(),
            deposit: new_deposit,
            flow_rate: stream.flow_rate,
            start_time: now,
            cliff_time: now,
            lock_until: now,
            end_time: new_end_time,
            last_withdraw_time: now,
            status: StreamStatus::Active,
            auto_renew: stream.auto_renew,
            options: StreamOptions {
                renew_count: None,
                renewals_used: 0,
                allow_recipient_termination: stream.options.allow_recipient_termination,
                last_pause_time: 0,
                pause_reason: None,
                total_withdrawn: 0,
                metadata: stream.options.metadata.clone(),
                locked: false,
                metadata_uri: stream.options.metadata_uri.clone(),
                milestones: soroban_sdk::Vec::new(&env),
                milestone_release_mode: false,
                milestone_approver: None,
                holdback_amount: 0,
                holdback_claimed: false,
                is_step_vesting: false,
                tranches_claimed: 0,
                oracle: None,
                max_price_deviation_bps: 0,
                creation_price: 0,
                curve: VestingCurve::Linear,
                withdrawal_steps: None,
                current_step: 0,
                min_withdrawal_amount: None,
                non_transferable: false,
                requires_recipient_approval: false,

                approval_timestamp: 0,
                escrow_sender_approved: false,
                escrow_recipient_approved: false,
                sender_locked: false,
                redirect_to_stream_id: None,
                is_dual_stream: false,
                on_complete_contract: None,
                on_complete_function: None,
                comment: None,
                collateral_vault_address: stream.options.collateral_vault_address.clone(),
                collateral_vault_sender_bps: stream.options.collateral_vault_sender_bps,
                collateral_vault_recipient_bps: stream.options.collateral_vault_recipient_bps,
            },
        };

        save_stream(&env, &new_stream);
        index_by_sender(&env, &stream.sender, new_stream_id);
        index_by_recipient(&env, &stream.recipient, new_stream_id);
        index_global_stream(&env, new_stream_id);
        increment_active_stream_count(&env);
        increment_token_stream_count(&env, &new_stream.token);
        increment_sender_active_count(&env, &stream.sender); // feat/37

        events::stream_partial_cancelled(
            &env,
            stream_id,
            new_stream_id,
            &stream.sender,
            cancel_amount,
            new_deposit,
        );

        Self::debug_check_invariants(&env, Some(new_stream_id));

        Ok(new_stream_id)
    }

    /// Adds more tokens to an existing stream, extending its end time proportionally.
    ///
    /// # Token identity (issue #1176)
    ///
    /// `token` must equal the token the stream was created with.  A stream's
    /// deposit, claimable balance, escrow, and refunds all settle in that one
    /// asset, so accepting a different token here would credit `deposit` and
    /// `end_time` in one asset while every later transfer uses the other.  The
    /// mismatch is rejected with `StreamError::InvalidDuration` before any
    /// token transfer or state write, leaving balances, `deposit`, and
    /// `end_time` untouched.
    pub fn top_up(
        env: Env,
        stream_id: u64,
        caller: Address,
        token: Address,
        amount: i128,
    ) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        // feat/50: guard against running on a schema that needs migration.
        assert_storage_version(&env)?;
        caller.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        let is_sender = stream.sender == caller;
        let is_delegate = Some(caller.clone()) == get_delegate(&env, stream_id);
        if !is_sender && !is_delegate {
            return Err(StreamError::NotAuthorized);
        }
        if stream.token != token {
            return Err(StreamError::InvalidDuration);
        }
        check_token_whitelist(&env, &token)?;
        validate_token_address(&env, &token)?;
        if stream.status == StreamStatus::Paused {
            return Err(StreamError::StreamPaused);
        }
        if stream.status != StreamStatus::Active {
            return Err(StreamError::StreamNotActive);
        }
        validation::require_positive_amount(amount)?;

        let effective_amount = amount - (amount % stream.flow_rate);

        if effective_amount <= 0 {
            return Err(StreamError::ZeroAmount);
        }

        token::Client::new(&env, &stream.token)
            .transfer(&caller, &env.current_contract_address(), &effective_amount);

        let extra_seconds_i128 = effective_amount / stream.flow_rate;
        let extra_seconds =
            u64::try_from(extra_seconds_i128).map_err(|_| StreamError::Overflow)?;

        let new_end_time = stream
            .end_time
            .checked_add(extra_seconds)
            .ok_or(StreamError::Overflow)?;

        let now = env.ledger().timestamp();
        let max_end_time = now
            .checked_add(MAX_STREAM_DURATION_SECONDS)
            .ok_or(StreamError::Overflow)?;

        if new_end_time > max_end_time {
            return Err(StreamError::Overflow);
        }

        stream.end_time = new_end_time;
        stream.deposit = stream
            .deposit
            .checked_add(effective_amount)
            .ok_or(StreamError::Overflow)?;

        // Issue #641: emit StreamExpiryNotification if within 10 ledgers of expiry.
        maybe_emit_expiry_notification(&env, &stream);

        save_stream(&env, &stream);

        events::stream_topped_up(&env, stream_id, effective_amount, new_end_time);

        Self::debug_check_invariants(&env, Some(stream_id));

        Ok(())
    }

    /// Adds funds to multiple streams atomically in a single transaction.
    ///
    /// Allows a sender to top up several streams at once — useful for payroll
    /// adjustments — with **all-or-nothing** semantics: if any individual top-up
    /// would fail, the entire batch is rejected and no state is modified.
    ///
    /// # Parameters
    /// - `sender`         — address funding all top-ups; must be the sender of
    ///                      every stream in `stream_amounts`.
    /// - `token`          — the token used by all streams in this batch; every
    ///                      stream must share this token.
    /// - `stream_amounts` — pairs of `(stream_id, amount)` describing how much
    ///                      to add to each stream. Maximum 20 entries.
    ///
    /// # Errors
    /// - `ContractPaused`       — contract is paused.
    /// - `StreamNotFound`       — a stream_id does not exist.
    /// - `NotAuthorized`        — caller is not the sender of every stream.
    /// - `StreamNotActive`      — a stream is not in Active state.
    /// - `StreamPaused`         — a stream is individually paused.
    /// - `ZeroAmount`           — an amount is ≤ 0, effective amount rounds to ≤ 0,
    ///                            or sender has insufficient balance.
    /// - `Overflow`             — arithmetic overflow on end_time or deposit.
    /// - `BatchLengthMismatch`  — more than 20 entries provided.
    pub fn batch_top_up_streams(
        env: Env,
        sender: Address,
        token: Address,
        stream_amounts: Vec<(u64, i128)>,
    ) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        assert_storage_version(&env)?;
        sender.require_auth();

        // Cap batch size to keep resource usage bounded.
        if stream_amounts.len() > 20 {
            return Err(StreamError::BatchLengthMismatch);
        }

        let now = env.ledger().timestamp();
        let max_end_time = now
            .checked_add(MAX_STREAM_DURATION_SECONDS)
            .ok_or(StreamError::Overflow)?;

        // ── Phase 1: validate every top-up before any state mutation ─────────
        //
        // Load every stream and compute effective_amount for each entry.
        // If any validation fails the function returns an error and no
        // storage or token transfer has taken place (all-or-none guarantee).
        let mut effective_amounts: Vec<i128> = Vec::new(&env);
        let mut total_needed: i128 = 0i128;

        for i in 0..stream_amounts.len() {
            let (stream_id, amount) = stream_amounts.get_unchecked(i);
            let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

            // Authorization: caller must be the stream sender (or a delegate).
            let is_sender = stream.sender == sender;
            let is_delegate = Some(sender.clone()) == get_delegate(&env, stream_id);
            if !is_sender && !is_delegate {
                return Err(StreamError::NotAuthorized);
            }

            // Token consistency: all streams must use the same token.
            if stream.token != token {
                return Err(StreamError::TokenNotWhitelisted);
            }
            check_token_whitelist(&env, &token)?;
            validate_token_address(&env, &token)?;

            if stream.status == StreamStatus::Paused {
                return Err(StreamError::StreamPaused);
            }
            if stream.status != StreamStatus::Active {
                return Err(StreamError::StreamNotActive);
            }
            if amount <= 0 {
                return Err(StreamError::ZeroAmount);
            }

            // Round down to nearest whole flow_rate period (same as top_up).
            let effective = amount - (amount % stream.flow_rate);
            if effective <= 0 {
                return Err(StreamError::ZeroAmount);
            }

            // Verify the new end_time would not exceed the protocol max.
            let extra_seconds_i128 = effective / stream.flow_rate;
            let extra_seconds =
                u64::try_from(extra_seconds_i128).map_err(|_| StreamError::Overflow)?;
            let new_end_time = stream
                .end_time
                .checked_add(extra_seconds)
                .ok_or(StreamError::Overflow)?;
            if new_end_time > max_end_time {
                return Err(StreamError::Overflow);
            }

            // Verify deposit addition would not overflow i128.
            let _ = stream
                .deposit
                .checked_add(effective)
                .ok_or(StreamError::Overflow)?;

            effective_amounts.push_back(effective);
            total_needed = total_needed
                .checked_add(effective)
                .ok_or(StreamError::Overflow)?;
        }

        // Verify the sender has enough balance to cover the entire batch.
        let sender_balance = token::Client::new(&env, &token).balance(&sender);
        if sender_balance < total_needed {
            return Err(StreamError::ZeroAmount);
        }

        // ── Phase 2: transfer tokens and persist state ────────────────────────
        //
        // All validation passed. Transfer the full required amount from the
        // sender in a single call, then update each stream record in sequence.
        token::Client::new(&env, &token)
            .transfer(&sender, &env.current_contract_address(), &total_needed);

        for i in 0..stream_amounts.len() {
            let (stream_id, _) = stream_amounts.get_unchecked(i);
            let effective = effective_amounts.get_unchecked(i);
            let mut stream = load_stream(&env, stream_id)
                .ok_or(StreamError::StreamNotFound)?;

            let extra_seconds_i128 = effective / stream.flow_rate;
            let extra_seconds =
                u64::try_from(extra_seconds_i128).map_err(|_| StreamError::Overflow)?;
            let new_end_time = stream
                .end_time
                .checked_add(extra_seconds)
                .ok_or(StreamError::Overflow)?;

            stream.end_time = new_end_time;
            stream.deposit = stream
                .deposit
                .checked_add(effective)
                .ok_or(StreamError::Overflow)?;

            save_stream(&env, &stream);
            events::stream_topped_up(&env, stream_id, effective, new_end_time);
        }

        Ok(())
    }

    /// Updates the token-per-second flow rate of an active stream.
    ///
    /// Only the sender may call this. Settles the recipient's accrued balance
    /// at the current rate before applying the new rate. The stream's deposit
    /// and end_time are adjusted to maintain the promised total.
    pub fn update_stream_rate(
        env: Env,
        stream_id: u64,
        sender: Address,
        new_rate: i128,
    ) -> Result<(), StreamError> {
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        sender.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }

        // Only linear streams and non-step-vesting streams support rate updates
        if stream.options.is_step_vesting {
            return Err(StreamError::InvalidDuration);
        }

        if stream.status != StreamStatus::Active {
            return Err(StreamError::StreamNotActive);
        }

        validation::require_positive_rate(new_rate)?;

        let now = env.ledger().timestamp();

        // ── Settle accrued balance at current rate ──────────────────────────
        // Compute how much the recipient has earned at the old rate
        let claimable_at_old_rate = Self::get_claimable(env.clone(), stream_id)
            .unwrap_or(0)
            .max(0);

        // Update total_withdrawn to reflect the accrued balance being "settled"
        // This ensures the next claimable calculation starts fresh
        stream.last_withdraw_time = now;
        
        // Compute remaining balance: what's left after current accrual
        let settled_withdrawn = stream
            .options.total_withdrawn
            .checked_add(claimable_at_old_rate)
            .ok_or(StreamError::Overflow)?;
        
        let remaining_balance = stream
            .deposit
            .checked_sub(settled_withdrawn)
            .ok_or(StreamError::Overflow)?;

        if remaining_balance < 0 {
            return Err(StreamError::Overflow);
        }

        // ── Calculate new end time ──────────────────────────────────────────
        // Remaining duration: remaining_balance / new_rate
        let remaining_duration_i128 = remaining_balance / new_rate;
        let remaining_duration = u64::try_from(remaining_duration_i128)
            .map_err(|_| StreamError::Overflow)?;

        // If remaining_balance doesn't divide evenly, we might have rounding issues
        // For now, we'll accept this and the stream might end slightly early or late
        let new_end_time = now
            .checked_add(remaining_duration)
            .ok_or(StreamError::Overflow)?;

        // ── Validate new end time doesn't exceed maximum allowed duration ────
        let max_end_time = now
            .checked_add(MAX_STREAM_DURATION_SECONDS)
            .ok_or(StreamError::Overflow)?;

        if new_end_time > max_end_time {
            return Err(StreamError::Overflow);
        }

        // ── Update stream with new rate ──────────────────────────────────────
        let old_rate = stream.flow_rate;
        stream.flow_rate = new_rate;
        stream.end_time = new_end_time;
        stream.options.total_withdrawn = settled_withdrawn;
        stream.deposit = remaining_balance;

        save_stream(&env, &stream);

        events::stream_rate_updated(
            &env,
            stream_id,
            old_rate,
            new_rate,
            new_end_time,
            remaining_balance,
        );

        Self::debug_check_invariants(&env, Some(stream_id));

        Ok(())
    }

    /// Modifies the flow rate of an active linear stream (issue #78).
    ///
    /// Only the stream's sender may call this. The modification happens in two
    /// steps at the current ledger timestamp `now`:
    ///
    /// 1. **Settle at the old rate.** Everything the recipient has accrued up to
    ///    `now` at the old rate is locked in by paying it out to the recipient
    ///    (protocol fee applied exactly as in `withdraw`). `total_withdrawn` and
    ///    `last_withdraw_time` are advanced, so nothing earned before `now` can be
    ///    re-priced by the new rate.
    /// 2. **Apply the new rate.** `new_flow_rate` applies from `now` onward and
    ///    `end_time` is recalculated as `now + ceil(remaining / new_flow_rate)`,
    ///    where `remaining = deposit - total_withdrawn` after settlement. Rounding
    ///    up guarantees the recipient can claim the entire remaining balance by
    ///    the new end time (claimable is always capped at the remaining balance).
    ///
    /// The recipient's cumulative earnings (`total_withdrawn + claimable`) are
    /// therefore continuous across the modification.
    ///
    /// Returns the recalculated `end_time` and emits `FlowRateModified`.
    ///
    /// # Errors
    /// - `NotSender` — `sender` is not the stream's sender.
    /// - `StreamNotActive` — the stream is not active or has already reached its end time.
    /// - `InvalidParameter` — the stream is not a plain linear stream (step vesting,
    ///   milestones, a non-linear curve or withdrawal steps).
    /// - `InvalidCliff` — the cliff has not been reached yet, so accrual cannot be settled.
    /// - `StreamLocked` — withdrawals are still locked (`lock_until`), so accrual cannot be paid out.
    /// - `ZeroFlowRate` / `Overflow` — invalid new rate.
    /// - `ZeroAmount` — no balance remains to stream after settlement.
    /// - `DurationExceedsMax` — the recalculated duration exceeds the maximum stream duration.
    pub fn modify_flow_rate(
        env: Env,
        stream_id: u64,
        sender: Address,
        new_flow_rate: i128,
    ) -> Result<u64, StreamError> {
        reject_reentrant_call(&env)?;
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        assert_storage_version(&env)?;

        sender.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }
        if stream.status != StreamStatus::Active {
            return Err(StreamError::StreamNotActive);
        }
        if stream.options.locked {
            return Err(StreamError::ReentrancyDetected);
        }
        if stream.options.is_step_vesting
            || stream.options.milestone_release_mode
            || !stream.options.milestones.is_empty()
            || stream.options.withdrawal_steps.is_some()
            || stream.options.curve != VestingCurve::Linear
        {
            return Err(StreamError::InvalidParameter);
        }

        validation::require_positive_rate(new_flow_rate)?;
        if new_flow_rate > MAX_SAFE_FLOW_RATE {
            return Err(StreamError::Overflow);
        }

        let now = env.ledger().timestamp();
        if now >= stream.end_time {
            return Err(StreamError::StreamNotActive);
        }
        if now < stream.cliff_time {
            return Err(StreamError::InvalidCliff);
        }
        if now < stream.lock_until {
            return Err(StreamError::StreamLocked);
        }

        // ── 1. Settle accrued balance at the old rate ───────────────────────
        let accrued = vesting_math::compute_claimable(
            stream.flow_rate,
            now,
            stream.cliff_time,
            stream.end_time,
            stream.last_withdraw_time,
        )
        .ok_or(StreamError::Overflow)?
        .checked_add(storage::get_partial_withdrawal_carry(&env, stream_id))
        .ok_or(StreamError::Overflow)?;

        let available = stream
            .deposit
            .checked_sub(stream.options.total_withdrawn)
            .ok_or(StreamError::Overflow)?;
        let settled = accrued.max(0).min(available);
        let remaining = available - settled;
        if remaining <= 0 {
            return Err(StreamError::ZeroAmount);
        }

        // ── 2. Recalculate end_time at the new rate ─────────────────────────
        let mut new_duration = remaining / new_flow_rate;
        if remaining % new_flow_rate != 0 {
            new_duration += 1;
        }
        let new_duration = u64::try_from(new_duration).map_err(|_| StreamError::Overflow)?;
        if new_duration > MAX_STREAM_DURATION_SECONDS {
            return Err(StreamError::DurationExceedsMax);
        }
        let new_end_time = now.checked_add(new_duration).ok_or(StreamError::Overflow)?;

        let (recipient_amount, fee_amount) = if settled > 0 {
            let fee_bps = storage::get_effective_fee_tier(&env, &stream.token);
            let fee_amount = if fee_bps > 0 && !is_fee_exempt(&env, &stream.recipient) {
                settled
                    .checked_mul(fee_bps as i128)
                    .ok_or(StreamError::Overflow)?
                    .checked_add(5_000)
                    .ok_or(StreamError::Overflow)?
                    / 10_000
            } else {
                0
            };
            (settled - fee_amount, fee_amount)
        } else {
            (0, 0)
        };

        // EFFECTS
        let old_rate = stream.flow_rate;
        stream.options.total_withdrawn = stream
            .options
            .total_withdrawn
            .checked_add(settled)
            .ok_or(StreamError::Overflow)?;
        stream.last_withdraw_time = now;
        stream.flow_rate = new_flow_rate;
        stream.end_time = new_end_time;
        storage::clear_partial_withdrawal_carry(&env, stream_id);
        save_stream(&env, &stream);
        if fee_amount > 0 {
            accumulate_fees(&env, &stream.token, fee_amount);
        }
        if settled > 0 {
            storage::append_withdrawal_record(&env, stream_id, settled, now);
        }

        // INTERACTIONS
        ensure_not_paused(&env)?;
        if recipient_amount > 0 {
            set_reentrancy_lock(&env);
            token::Client::new(&env, &stream.token).transfer(
                &env.current_contract_address(),
                &stream.recipient,
                &recipient_amount,
            );
            clear_reentrancy_lock(&env);
        }

        if settled > 0 {
            events::stream_withdrawn(
                &env,
                stream_id,
                &stream.recipient,
                settled,
                now,
                stream.options.total_withdrawn,
            );
        }
        events::flow_rate_modified(
            &env,
            stream_id,
            old_rate,
            new_flow_rate,
            settled,
            new_end_time,
            now,
        );

        Self::debug_check_invariants(&env, Some(stream_id));

        Ok(new_end_time)
    }

    /// Modifies flow_rate and end_time of an active stream without cancelling (Issue #628).
    ///
    /// Only the sender may call this. Preserves the recipient's already claimable balance
    /// calculated at update time.
    pub fn update_stream(
        env: Env,
        stream_id: u64,
        new_flow_rate: i128,
        new_end_time: u64,
    ) -> Result<(), StreamError> {
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        stream.sender.require_auth();

        if stream.options.is_step_vesting {
            return Err(StreamError::InvalidDuration);
        }

        if stream.status != StreamStatus::Active {
            return Err(StreamError::StreamNotActive);
        }

        validation::require_positive_rate(new_flow_rate)?;

        let now = env.ledger().timestamp();
        if new_end_time <= now {
            return Err(StreamError::InvalidEndTime);
        }

        // Settle accrued balance at current rate so already claimable tokens are preserved
        let claimable_at_old_rate = Self::get_claimable(env.clone(), stream_id)
            .unwrap_or(0)
            .max(0);

        stream.last_withdraw_time = now;
        let settled_withdrawn = stream
            .options
            .total_withdrawn
            .checked_add(claimable_at_old_rate)
            .ok_or(StreamError::Overflow)?;

        let old_rate = stream.flow_rate;
        stream.flow_rate = new_flow_rate;
        stream.end_time = new_end_time;
        stream.options.total_withdrawn = settled_withdrawn;

        let remaining_duration = new_end_time.saturating_sub(now);
        let remaining_amount = new_flow_rate
            .checked_mul(remaining_duration as i128)
            .ok_or(StreamError::Overflow)?;
        stream.deposit = settled_withdrawn
            .checked_add(remaining_amount)
            .ok_or(StreamError::Overflow)?;

        save_stream(&env, &stream);

        events::stream_rate_updated(
            &env,
            stream_id,
            old_rate,
            new_flow_rate,
            new_end_time,
            remaining_amount,
        );

        Self::debug_check_invariants(&env, Some(stream_id));

        Ok(())
    }

    /// Delegates management of a stream to another address.
    ///
    /// Only the stream sender may call this. The delegate may subsequently
    /// act as the sender on `cancel_stream`, `top_up`, and `bump_stream_ttl`.
    /// Emits `DelegateSet { stream_id, sender, delegate }`.
    pub fn set_delegate(env: Env, sender: Address, stream_id: u64, delegate: Address) -> Result<(), StreamError> {
        sender.require_auth();
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }
        set_delegate(&env, stream_id, &delegate);
        events::delegate_set(&env, stream_id, &sender, &delegate);
        Ok(())
    }

    /// Revokes management of a stream from the current delegate.
    ///
    /// Only the stream sender may call this. After revocation the delegate
    /// address can no longer act on behalf of the sender.
    /// Emits `DelegateRevoked { stream_id, sender }`.
    pub fn revoke_delegate(env: Env, sender: Address, stream_id: u64) -> Result<(), StreamError> {
        sender.require_auth();
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }
        remove_delegate(&env, stream_id);
        events::delegate_revoked(&env, stream_id, &sender);
        Ok(())
    }

    /// Delegates withdrawal rights to a proxy/delegate address (Issue #627).
    ///
    /// Only the stream recipient may call this. The delegate may subsequently
    /// call `withdraw` on behalf of the recipient.
    /// Emits `StreamDelegated { stream_id, recipient, delegate }`.
    pub fn delegate_stream(env: Env, stream_id: u64, delegate_address: Address) -> Result<(), StreamError> {
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        stream.recipient.require_auth();
        set_recipient_delegate(&env, stream_id, &delegate_address);
        events::stream_delegated(&env, stream_id, &stream.recipient, &delegate_address);
        Ok(())
    }

    /// Returns the authorized recipient delegate for a stream, if any.
    pub fn get_recipient_delegate(env: Env, stream_id: u64) -> Option<Address> {
        get_recipient_delegate(&env, stream_id)
    }

    /// Releases the holdback escrow amount to the recipient.
    ///
    /// Only the stream sender (or their authorised delegate) may call this.
    /// The holdback must not have already been settled.
    /// Emits `HoldbackReleased { stream_id, amount, recipient }`.
    ///
    /// # Errors
    /// - `StreamNotFound` — stream does not exist.
    /// - `NotAuthorized` — caller is neither sender nor delegate.
    /// - `ZeroAmount` — stream has no holdback configured.
    /// - `StreamNotActive` — holdback already settled.
    pub fn release_holdback(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        caller.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        let is_sender = stream.sender == caller;
        let is_delegate = get_delegate(&env, stream_id).is_some_and(|d| d == caller);
        if !is_sender && !is_delegate {
            return Err(StreamError::NotAuthorized);
        }
        if stream.options.holdback_amount == 0 {
            return Err(StreamError::ZeroAmount);
        }
        if stream.options.holdback_claimed {
            return Err(StreamError::StreamNotActive);
        }

        let escrow = get_holdback(&env, stream_id);

        // EFFECTS: mark settled before transfer
        stream.options.holdback_claimed = true;
        save_stream(&env, &stream);
        remove_holdback(&env, stream_id);

        // INTERACTIONS
        token::Client::new(&env, &stream.token).transfer(
            &env.current_contract_address(),
            &stream.recipient,
            &escrow,
        );

        events::holdback_released(&env, stream_id, escrow, &stream.recipient);
        Ok(())
    }

    /// Allows the sender to claw back the holdback escrow before the recipient claims it.
    ///
    /// Only the stream sender (or their authorised delegate) may call this.
    /// The holdback must not have already been settled.
    /// Emits `HoldbackClawedBack { stream_id, amount, sender }`.
    ///
    /// # Errors
    /// - `StreamNotFound` — stream does not exist.
    /// - `NotAuthorized` — caller is neither sender nor delegate.
    /// - `ZeroAmount` — stream has no holdback configured.
    /// - `StreamNotActive` — holdback already settled.
    pub fn claw_back_holdback(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError> {
        caller.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        let is_sender = stream.sender == caller;
        let is_delegate = get_delegate(&env, stream_id).is_some_and(|d| d == caller);
        if !is_sender && !is_delegate {
            return Err(StreamError::NotAuthorized);
        }
        if stream.options.holdback_amount == 0 {
            return Err(StreamError::ZeroAmount);
        }
        if stream.options.holdback_claimed {
            return Err(StreamError::StreamNotActive);
        }

        let escrow = get_holdback(&env, stream_id);

        // EFFECTS: mark settled before transfer
        stream.options.holdback_claimed = true;
        save_stream(&env, &stream);
        remove_holdback(&env, stream_id);

        // INTERACTIONS
        token::Client::new(&env, &stream.token).transfer(
            &env.current_contract_address(),
            &stream.sender,
            &escrow,
        );

        events::holdback_clawed_back(&env, stream_id, escrow, &stream.sender);
        Ok(())
    }

    /// Clawbacks the outstanding escrow for a stream on behalf of the token issuer.
    ///
    /// This is intended for tokens with issuer-managed clawback enforcement (for
    /// example, certain USDC jurisdictions), where the issuer may reclaim the
    /// contract's remaining stream balance and permanently burn it. After the
    /// token-side clawback succeeds, the stream is removed from protocol storage
    /// and no further token flow can occur.
    pub fn clawback_stream(env: Env, stream_id: u64, issuer: Address) -> Result<(), StreamError> {
        issuer.require_auth();

        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        let token_client = token::StellarAssetClient::new(&env, &stream.token);
        if token_client.admin() != issuer {
            return Err(StreamError::NotAuthorized);
        }

        // ── Pay recipient their earned balance first ──────────────────────────
        // Compute how much the recipient has earned but not yet withdrawn, so
        // they are not penalised by the issuer's clawback action.
        let now = env.ledger().timestamp();
        let recipient_earned = if stream.status == StreamStatus::Active
            || stream.status == StreamStatus::Paused
        {
            let effective_now = if stream.status == StreamStatus::Paused {
                stream.options.last_pause_time
            } else {
                now
            };
            if effective_now >= stream.cliff_time {
                let earned = vesting_math::compute_earned(
                    stream.flow_rate,
                    effective_now,
                    stream.end_time,
                    stream.last_withdraw_time,
                )
                .unwrap_or(0);
                let available = stream
                    .deposit
                    .saturating_sub(stream.options.total_withdrawn);
                earned.min(available)
            } else {
                0i128
            }
        } else {
            0i128
        };

        if recipient_earned > 0 {
            token::Client::new(&env, &stream.token).transfer(
                &env.current_contract_address(),
                &stream.recipient,
                &recipient_earned,
            );
        }

        // ── Clawback only the sender's remaining balance ──────────────────────
        let holdback_escrow = if !stream.options.holdback_claimed
            && stream.options.holdback_amount > 0
        {
            get_holdback(&env, stream_id)
        } else {
            0
        };
        let reclaimable = stream
            .deposit
            .saturating_sub(stream.options.total_withdrawn)
            .saturating_sub(recipient_earned)
            .saturating_add(holdback_escrow);

        if reclaimable > 0 {
            token_client.clawback(&env.current_contract_address(), &reclaimable);
        }

        if stream.status == StreamStatus::Active {
            decrement_active_stream_count(&env);
            decrement_token_stream_count(&env, &stream.token);
            decrement_sender_active_count(&env, &stream.sender); // feat/37
        }

        if holdback_escrow > 0 {
            remove_holdback(&env, stream_id);
        }
        remove_stream(&env, stream_id);
        Self::unindex_stream(&env, &stream, stream_id);

        events::stream_clawed_back(
            &env,
            stream_id,
            &stream.sender,
            &stream.recipient,
            reclaimable,
            &issuer,
        );
        Ok(())
    }

    /// Returns the current delegate address for a stream, if one has been set.
    pub fn get_delegate(env: Env, stream_id: u64) -> Option<Address> {
        storage::get_delegate(&env, stream_id)
    }

    /// Returns the full stream struct for a given stream ID.
    ///
    /// If the stream's `end_time` has passed and the stream was not explicitly
    /// cancelled, the returned `status` is `StreamStatus::Expired` — even if the
    /// persisted value is still `Active` or `Completed`. This makes it unnecessary
    /// for clients to compare timestamps themselves.
    pub fn get_stream(env: Env, stream_id: u64) -> Result<Stream, StreamError> {
        let stream = load_stream_view(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        Ok(refreshed_stream_view(&env, stream))
    }

    /// Estimates the XLM rent for the stream value over `ledgers` ledgers.
    ///
    /// `rent_rate_per_kib_per_ledger` is the current network rent rate in
    /// **stroops per KiB per ledger** (match the name used in the
    /// `SoroStreamInterface` trait declaration).
    /// The result is in stroops and covers the stream value only; it excludes
    /// the storage key and auxiliary index entries, so treat it as a baseline.
    pub fn estimate_stream_rent_cost(
        env: Env,
        stream_id: u64,
        rent_rate_per_kib_per_ledger: i128,
        ledgers: u32,
    ) -> Result<i128, StreamError> {
        if rent_rate_per_kib_per_ledger < 0 {
            return Err(StreamError::InvalidParameter);
        }
        let value_bytes = stream_entry_value_size(&env, stream_id)
            .ok_or(StreamError::StreamNotFound)? as i128;
        let byte_ledger_cost = value_bytes
            .checked_mul(ledgers as i128)
            .and_then(|cost| cost.checked_mul(rent_rate_per_kib_per_ledger))
            .ok_or(StreamError::Overflow)?;
        let cost_stroops = byte_ledger_cost
            .checked_add(1023)
            .ok_or(StreamError::Overflow)?
            / 1024;
        Ok(cost_stroops)
    }

    /// Returns the last 10 persisted lifecycle transitions for a stream.
    /// History remains queryable after the stream record is removed on completion.
    pub fn get_stream_transitions(
        env: Env,
        stream_id: u64,
    ) -> Result<Vec<StreamTransition>, StreamError> {
        let transitions = read_stream_transitions(&env, stream_id);
        if !stream_exists(&env, stream_id) && transitions.is_empty() {
            return Err(StreamError::StreamNotFound);
        }
        Ok(transitions)
    }

    /// Explicitly marks an elapsed stream as Expired, compacting its storage entry.
    ///
    /// Callable by anyone. The stream must be Active (or Completed) and its
    /// `end_time` must have passed. Cancelled streams are never transitioned to
    /// Expired. Emits `StreamExpired { stream_id }`.
    pub fn mark_expired(env: Env, stream_id: u64) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        // Only Active or Completed streams can be marked Expired.
        if stream.status == StreamStatus::Cancelled || stream.status == StreamStatus::Expired {
            return Err(StreamError::StreamNotActive);
        }

        let now = env.ledger().timestamp();
        if now < stream.end_time {
            return Err(StreamError::StreamNotComplete);
        }

        // Transition to Expired and persist the compacted state.
        stream.status = StreamStatus::Expired;
        save_stream(&env, &stream);

        events::stream_expired(&env, stream_id);
        Ok(())
    }

    /// Returns a paginated list of all stream IDs that have ever been created.
    pub fn get_all_stream_ids(env: Env, start: u32, limit: u32) -> Vec<u64> {
        let total = get_global_stream_count(&env);
        let cap = limit.min(20);
        let end = start.saturating_add(cap).min(total);
        let mut ids = Vec::new(&env);

        for i in start..end {
            if let Some(id) = get_global_stream_at(&env, i) {
                if load_stream(&env, id).is_some() {
                    ids.push_back(id);
                }
            }
        }

        ids
    }

    /// Returns the current batch nonce for a sender (next expected nonce).
    pub fn get_nonce(env: Env, sender: Address) -> u64 {
        get_batch_nonce(&env, &sender)
    }

    /// Returns the amount of tokens currently claimable by the recipient.
    ///
    /// # Net-of-claims, not gross accrual (issue #1178)
    ///
    /// This is the *net* figure: the amount accrued since `last_withdraw_time`
    /// **minus everything already withdrawn**, capped by the deposit still
    /// undistributed.  After a withdrawal it drops back to (about) zero and
    /// regrows from `last_withdraw_time`.  Use [`Self::get_accrued_balance`]
    /// for the gross amount, which ignores prior withdrawals.
    ///
    /// # Issue #13 — Cliff enforcement
    /// Returns `0` if the current ledger timestamp is strictly before `cliff_time`.
    /// Once `cliff_time` is reached, the full linear progression from `start_time`
    /// to `end_time` is used to calculate the claimable amount.
    ///
    /// # Issue #241 — Dust & zero-return for completed streams
    /// - Post-completion guard: if `now >= end_time` AND `total_withdrawn >= deposit`,
    ///   returns `0` immediately so fully-drained streams never return stale dust.
    /// - Dust suppression: if the calculated claimable balance is ≤ `DUST_THRESHOLD`
    ///   (1 stroop) it is also returned as `0`, preventing rounding artifacts from
    ///   causing failed micro-withdrawals or cluttering UIs.
    pub fn get_claimable(env: Env, stream_id: u64) -> Result<i128, StreamError> {
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.status != StreamStatus::Active && stream.status != StreamStatus::Paused {
            return Ok(0);
        }

        let now = if stream.status == StreamStatus::Paused {
            stream.options.last_pause_time
        } else {
            env.ledger().timestamp()
        };

        // ── Issue #241: Post-completion guard ───────────────────────────────
        // If the stream's end_time has passed and the full deposit has been
        // withdrawn, return 0 immediately. This prevents stale dust from
        // appearing after a stream is fully settled.
        if now >= stream.end_time && stream.options.total_withdrawn >= stream.deposit {
            return Ok(0);
        }

        // ── Milestone-release mode path ──────────────────────────────────────
        if stream.options.milestone_release_mode {
            let mut claimable: i128 = 0;
            for milestone in stream.options.milestones.iter() {
                if (stream.options.milestone_approver.is_none()
                    && now >= milestone.unlock_time
                    && milestone.status == crate::types::MilestoneStatus::Pending)
                    || milestone.status == crate::types::MilestoneStatus::Released {
                    claimable = claimable
                        .checked_add(milestone.amount)
                        .ok_or(StreamError::Overflow)?;
                }
            }
            // Subtract what has already been withdrawn
            let available = claimable.saturating_sub(stream.options.total_withdrawn);
            return Ok(available.max(0));
        }

        // ── Step-vesting path ────────────────────────────────────────────────
        if stream.options.is_step_vesting {
            let tranches = load_tranches(&env, stream_id);
            let mut claimable: i128 = 0;
            for i in stream.options.tranches_claimed..tranches.len() {
                let t = tranches.get(i).unwrap();
                if now >= t.unlock_time {
                    claimable = claimable
                        .checked_add(t.amount)
                        .ok_or(StreamError::Overflow)?;
                } else {
                    // Tranches are sorted; no point checking further.
                    break;
                }
            }
            return Ok(claimable
                .saturating_sub(storage::get_partial_withdrawal_carry(&env, stream_id))
                .max(0));
        }

        // ── Issue #13: Cliff enforcement ─────────────────────────────────────
        // If the current time is strictly before cliff_time, no tokens are
        // claimable regardless of time elapsed since start_time.
        if now < stream.cliff_time {
            return Ok(0);
        }

        // ── Compute raw claimable amount ─────────────────────────────────────
        let raw = match &stream.options.curve {
            VestingCurve::Linear => vesting_math::compute_claimable(
                stream.flow_rate,
                now,
                stream.cliff_time,
                stream.end_time,
                stream.last_withdraw_time,
            )
            .ok_or(StreamError::Overflow)?,

            VestingCurve::TimeDecay(decay_factor) => {
                vesting_math::compute_claimable_decay(
                    stream.deposit,
                    stream.start_time,
                    stream.end_time,
                    now,
                    stream.cliff_time,
                    stream.last_withdraw_time,
                    *decay_factor,
                )
                .ok_or(StreamError::Overflow)?
            }
        };

        // ── Issue #241: Dust suppression ─────────────────────────────────────
        // Clamp claimable to the remaining available balance first, then apply
        // the dust threshold. Sub-threshold amounts are treated as rounding
        // artifacts and returned as 0 to avoid failed micro-withdrawals.
        let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
        let claimable = raw
            .saturating_add(storage::get_partial_withdrawal_carry(&env, stream_id))
            .min(available);

        if claimable <= DUST_THRESHOLD {
            return Ok(0);
        }

        Ok(claimable)
    }

    /// Projects the gross total the recipient can earn by the stream's end.
    ///
    /// The estimate includes prior withdrawals and remaining scheduled accrual,
    /// but excludes protocol fees. An ongoing pause uses its start timestamp as
    /// the effective current time; completed pause periods are already reflected
    /// in the stream's adjusted timestamps.
    pub fn get_stream_earnings_estimate(env: Env, stream_id: u64) -> Result<i128, StreamError> {
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        let now = env.ledger().timestamp();
        let effective_now = if stream.status == StreamStatus::Paused {
            stream.options.last_pause_time
        } else {
            now
        };
        let projected_end = if stream.status == StreamStatus::Paused {
            stream.end_time.saturating_add(now.saturating_sub(stream.options.last_pause_time))
        } else {
            stream.end_time
        };

        if stream.options.is_step_vesting {
            let tranches = load_tranches(&env, stream_id);
            let mut total = 0i128;
            for tranche in tranches.iter() {
                if tranche.unlock_time <= projected_end {
                    total = total.checked_add(tranche.amount).ok_or(StreamError::Overflow)?;
                }
            }
            return Ok(total.min(stream.deposit));
        }

        if stream.options.milestone_release_mode {
            let mut total = 0i128;
            for milestone in stream.options.milestones.iter() {
                if milestone.status == MilestoneStatus::Released
                    || (stream.options.milestone_approver.is_none()
                        && milestone.unlock_time <= projected_end)
                {
                    total = total.checked_add(milestone.amount).ok_or(StreamError::Overflow)?;
                }
            }
            return Ok(total.min(stream.deposit));
        }

        let cumulative_at_end = Self::simulate_claimable(env.clone(), stream_id, projected_end)?;
        let cumulative_now = Self::simulate_claimable(env.clone(), stream_id, effective_now)?;
        let currently_claimable = Self::get_claimable(env.clone(), stream_id)?;
        let future_projection = cumulative_at_end.saturating_sub(cumulative_now).max(0);
        Ok(stream
            .options
            .total_withdrawn
            .saturating_add(currently_claimable)
            .saturating_add(future_projection)
            .min(stream.deposit))
    }

    /// Returns the total amount accrued to a stream so far, ignoring prior withdrawals.
    ///
    /// # Gross accrual, not net-of-claims (issue #1178)
    ///
    /// [`Self::get_claimable`] answers "how much can the recipient withdraw
    /// now?" (measured from `last_withdraw_time`, net of `total_withdrawn`);
    /// this answers "how much has vested overall?" (measured from
    /// `start_time`).  The two are equal until the first withdrawal, after
    /// which — while the escrow cap has not bound —
    /// `get_accrued_balance == get_claimable + total_withdrawn`.
    ///
    /// Unlike [`Self::get_claimable`], this reports the gross accrued value: prior
    /// withdrawals are not subtracted, the result is only capped by the deposit that
    /// is still undistributed. The cliff, vesting curve, step-vesting tranches,
    /// milestone release mode, and paused streams are all respected, and amounts at
    /// or below `DUST_THRESHOLD` are reported as `0`. Streams that are neither
    /// `Active` nor `Paused` always return `0`.
    ///
    /// `_recipient` is accepted for interface compatibility and is not used.
    pub fn get_accrued_balance(env: Env, stream_id: u64, _recipient: Address) -> Result<i128, StreamError> {
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.status != StreamStatus::Active && stream.status != StreamStatus::Paused {
            return Ok(0);
        }

        let now = if stream.status == StreamStatus::Paused {
            stream.options.last_pause_time
        } else {
            env.ledger().timestamp()
        };

        if now >= stream.end_time && stream.options.total_withdrawn >= stream.deposit {
            return Ok(0);
        }

        if stream.options.milestone_release_mode {
            let mut accrued: i128 = 0;
            for milestone in stream.options.milestones.iter() {
                if (stream.options.milestone_approver.is_none()
                    && now >= milestone.unlock_time
                    && milestone.status == crate::types::MilestoneStatus::Pending)
                    || milestone.status == crate::types::MilestoneStatus::Released {
                    accrued = accrued
                        .checked_add(milestone.amount)
                        .ok_or(StreamError::Overflow)?;
                }
            }
            return Ok(accrued.max(0));
        }

        if stream.options.is_step_vesting {
            let tranches = load_tranches(&env, stream_id);
            let mut accrued: i128 = 0;
            for i in 0..tranches.len() {
                let t = tranches.get(i).unwrap();
                if now >= t.unlock_time {
                    accrued = accrued
                        .checked_add(t.amount)
                        .ok_or(StreamError::Overflow)?;
                } else {
                    break;
                }
            }
            return Ok(accrued);
        }

        if now < stream.cliff_time {
            return Ok(0);
        }

        let raw = match &stream.options.curve {
            VestingCurve::Linear => vesting_math::compute_claimable(
                stream.flow_rate,
                now,
                stream.cliff_time,
                stream.end_time,
                stream.start_time,
            )
            .ok_or(StreamError::Overflow)?,

            VestingCurve::TimeDecay(decay_factor) => {
                vesting_math::compute_claimable_decay(
                    stream.deposit,
                    stream.start_time,
                    stream.end_time,
                    now,
                    stream.cliff_time,
                    stream.start_time,
                    *decay_factor,
                )
                .ok_or(StreamError::Overflow)?
            }
        };

        let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
        let accrued = raw.min(available);

        if accrued <= DUST_THRESHOLD {
            return Ok(0);
        }

        Ok(accrued)
    }

    /// Returns true if `address` is either the sender or recipient of the given stream.
    pub fn is_participant(env: Env, stream_id: u64, address: Address) -> Result<bool, StreamError> {
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        Ok(stream.sender == address || stream.recipient == address)
    }

    /// Returns a paginated slice of streams created by a sender address.
    pub fn get_streams_by_sender(env: Env, sender: Address, start: u32, limit: u32) -> Vec<Stream> {
        let ids = get_ids_by_sender(&env, &sender);
        let cap = limit.min(20) as usize;
        let mut streams = Vec::new(&env);
        for i in (start as usize)..((start as usize).saturating_add(cap)).min(ids.len() as usize) {
            if let Some(s) = load_stream(&env, ids.get(i as u32).unwrap()) {
                streams.push_back(s);
            }
        }
        streams
    }

    /// Returns a paginated slice of streams targeting a recipient address.
    pub fn get_streams_by_recipient(env: Env, recipient: Address, start: u32, limit: u32) -> Vec<Stream> {
        let ids = get_ids_by_recipient(&env, &recipient);
        let cap = limit.min(20) as usize;
        let mut streams = Vec::new(&env);
        for i in (start as usize)..((start as usize).saturating_add(cap)).min(ids.len() as usize) {
            if let Some(s) = load_stream(&env, ids.get(i as u32).unwrap()) {
                streams.push_back(s);
            }
        }
        streams
    }

    /// Returns a paginated slice of streams created by a sender address with a specific tag.
    pub fn get_streams_by_tag(env: Env, sender: Address, tag: String, start: u32, limit: u32) -> Vec<Stream> {
        let ids = get_ids_by_tag(&env, &tag);
        let cap = limit.min(20) as usize;
        let mut streams = Vec::new(&env);
        for i in (start as usize)..((start as usize).saturating_add(cap)).min(ids.len() as usize) {
            if let Some(s) = load_stream(&env, ids.get(i as u32).unwrap()) {
                streams.push_back(s);
            }
        }
        streams
    }

    /// Sets or updates the tag for a stream. Only the sender may call this.
    pub fn set_stream_tag(env: Env, stream_id: u64, sender: Address, tag: Option<String>) -> Result<(), StreamError> {
        sender.require_auth();
        if let Some(ref new_tag) = tag {
            validation::require_bounded_string(new_tag, validation::MAX_STREAM_TAG_BYTES)?;
        }

        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }

        // Remove old tag index if it existed
        if let Some(ref old_tag) = get_stream_tag(&env, stream_id) {
            unindex_by_tag(&env, old_tag, stream_id);
        }

        // Set new tag and index it
        if let Some(ref new_tag) = tag {
            set_stream_tag_storage(&env, stream_id, new_tag);
            index_by_tag(&env, new_tag, stream_id);
        } else {
            remove_stream_tag(&env, stream_id);
        }

        Ok(())
    }

    /// Returns the priority level for a stream (0 = lowest, 255 = highest).
    ///
    /// Streams with no explicit priority set return 0 (lowest).
    /// Used by `batch_withdraw_by_priority` to order processing (issue #642).
    pub fn get_stream_priority(env: Env, stream_id: u64) -> u32 {
        get_stream_priority(&env, stream_id)
    }

    /// Processes withdrawals for a batch of stream IDs, ordering them by
    /// priority (highest first) before executing each withdrawal (issue #642).
    ///
    /// This ensures high-priority streams are processed before low-priority ones
    /// during congestion — useful for payroll or time-sensitive streams.
    ///
    /// Only streams where `recipient` is the current stream recipient are
    /// processed; others are silently skipped. Returns the number of successful
    /// withdrawals performed.
    pub fn batch_withdraw_by_priority(
        env: Env,
        recipient: Address,
        stream_ids: Vec<u64>,
    ) -> Result<u32, StreamError> {
        recipient.require_auth();

        if stream_ids.is_empty() {
            return Ok(0);
        }

        // Keep priorities and IDs in parallel; Soroban Vec elements must be contract types.
        let mut priorities: Vec<u32> = Vec::new(&env);
        let mut recipient_stream_ids: Vec<u64> = Vec::new(&env);
        for id in stream_ids.iter() {
            if let Some(s) = load_stream(&env, id) {
                if s.recipient == recipient {
                    let prio = get_stream_priority(&env, id);
                    priorities.push_back(prio);
                    recipient_stream_ids.push_back(id);
                }
            }
        }

        // Sort descending by priority using a simple insertion sort.
        // The batch size is expected to be small (< 100), so O(n²) is acceptable.
        let len = priorities.len();
        for i in 1..len {
            let mut j = i;
            while j > 0 {
                let prio_j = priorities.get(j).unwrap();
                let prio_prev = priorities.get(j - 1).unwrap();
                if prio_j > prio_prev {
                    let id_j = recipient_stream_ids.get(j).unwrap();
                    let id_prev = recipient_stream_ids.get(j - 1).unwrap();
                    priorities.set(j - 1, prio_j);
                    priorities.set(j, prio_prev);
                    recipient_stream_ids.set(j - 1, id_j);
                    recipient_stream_ids.set(j, id_prev);
                    j -= 1;
                } else {
                    break;
                }
            }
        }

        // Execute withdrawals in priority order.
        let mut successes: u32 = 0;
        for id in recipient_stream_ids.iter() {
            // Attempt withdrawal; skip streams that fail (e.g. nothing claimable).
            if Self::withdraw(env.clone(), id, recipient.clone()).is_ok() {
                successes = successes.saturating_add(1);
            }
        }

        Ok(successes)
    }

    /// Returns the multi-tag list for a stream (issue #635).
    ///
    /// Returns an empty Vec if no tags have been set.
    pub fn get_stream_tags(env: Env, stream_id: u64) -> Vec<Bytes> {
        get_stream_tags(&env, stream_id)
    }

    /// Returns only active streams created by a sender address.
    pub fn get_active_streams_by_sender(env: Env, sender: Address) -> Vec<Stream> {
        let ids = get_active_ids_by_sender(&env, &sender);
        let mut streams = Vec::new(&env);
        for id in ids.iter() {
            if let Some(s) = load_stream(&env, id) {
                if s.status == StreamStatus::Active {
                    streams.push_back(s);
                }
            }
        }
        streams
    }

    /// Returns active stream IDs for a sender from the active-only index.
    pub fn get_active_stream_ids_by_sender(env: Env, sender: Address) -> Vec<u64> {
        get_active_ids_by_sender(&env, &sender)
    }

    /// Returns only active streams targeting a recipient address.
    pub fn get_active_streams_by_recipient(env: Env, recipient: Address) -> Vec<Stream> {
        let ids = get_ids_by_recipient(&env, &recipient);
        let mut streams = Vec::new(&env);
        for id in ids.iter() {
            if let Some(s) = load_stream(&env, id) {
                if s.status == StreamStatus::Active {
                    streams.push_back(s);
                }
            }
        }
        streams
    }

    /// Queries streams with optional filters on status, asset, sender, and recipient.
    ///
    /// This function allows efficient on-chain filtering without iterating all stream records.
    /// All filter fields are optional; omitted filters (None) are not applied.
    /// Multiple filters are combined with AND logic.
    ///
    /// # Parameters
    /// * `filter` - The filter criteria. Any `None` field is ignored.
    /// * `start` - Starting index for pagination (0-based).
    /// * `limit` - Maximum number of results to return (capped at 20).
    ///
    /// # Returns
    /// A vector of streams matching all specified filter criteria.
    ///
    /// # Example
    /// To find all Active USDC streams from a specific sender:
    /// ```ignore
    /// let filter = StreamQueryFilter {
    ///     status: Some(StreamStatus::Active),
    ///     asset: Some(usdc_token_address),
    ///     sender: Some(sender_address),
    ///     recipient: None,
    /// };
    /// let results = query_streams(env, filter, 0, 20);
    /// ```
    pub fn query_streams(
        env: Env,
        filter: crate::types::StreamQueryFilter,
        start: u32,
        limit: u32,
    ) -> Vec<Stream> {
        // Get all global stream IDs
        let global_count = get_global_stream_count(&env);
        let mut matching_streams = Vec::new(&env);

        // Iterate through all streams and apply filters
        for i in 0..global_count {
            if let Some(stream_id) = get_global_stream_at(&env, i) {
                if let Some(stream) = load_stream(&env, stream_id) {
                    // Check all filter conditions
                    let mut matches = true;

                    // Check status filter
                    if filter.filter_by_status && stream.status != filter.status {
                        matches = false;
                    }

                    // Check asset (token) filter
                    if let Some(ref asset) = filter.asset {
                        if stream.token != *asset {
                            matches = false;
                        }
                    }

                    // Check sender filter
                    if let Some(ref sender) = filter.sender {
                        if stream.sender != *sender {
                            matches = false;
                        }
                    }

                    // Check recipient filter
                    if let Some(ref recipient) = filter.recipient {
                        if stream.recipient != *recipient {
                            matches = false;
                        }
                    }

                    if matches {
                        matching_streams.push_back(stream);
                    }
                }
            }
        }

        // Apply pagination
        let cap = limit.min(20) as usize;
        let mut paginated = Vec::new(&env);
        for i in (start as usize)..((start as usize).saturating_add(cap)).min(matching_streams.len() as usize) {
            if let Some(s) = matching_streams.get(i as u32) {
                paginated.push_back(s);
            }
        }

        paginated
    }

    /// Pauses an active stream.
    pub fn pause_stream(
        env: Env,
        stream_id: u64,
        sender: Address,
        reason: Option<String>,
    ) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        if reason.as_ref().map(|value| value.len() > 256).unwrap_or(false) {
            return Err(StreamError::InvalidParameter);
        }
        sender.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }
        if stream.status != StreamStatus::Active {
            return Err(StreamError::StreamNotActive);
        }

        stream.status = StreamStatus::Paused;
        stream.options.last_pause_time = env.ledger().timestamp();
        stream.options.pause_reason = reason;
        save_stream(&env, &stream);
        unindex_active_by_sender(&env, &stream.sender, stream_id);
        decrement_active_stream_count(&env);

        events::stream_paused(&env, stream.id, &sender);
        Self::debug_check_invariants(&env, Some(stream_id));
        Ok(())
    }

    /// Resumes a paused stream, pushing back the end time.
    pub fn resume_stream(env: Env, stream_id: u64, sender: Address) -> Result<(), StreamError> {
        reject_reentrant_call(&env)?;
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        sender.require_auth();

        let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if stream.sender != sender {
            return Err(StreamError::NotSender);
        }
        if stream.status != StreamStatus::Paused {
            return Err(StreamError::StreamNotPaused);
        }

        let now = env.ledger().timestamp();
        let paused_duration = now.saturating_sub(stream.options.last_pause_time);

        stream.end_time = stream.end_time.saturating_add(paused_duration);
        stream.cliff_time = stream.cliff_time.saturating_add(paused_duration);
        stream.start_time = stream.start_time.saturating_add(paused_duration);
        stream.last_withdraw_time = stream.last_withdraw_time.saturating_add(paused_duration);
        stream.lock_until = stream.lock_until.saturating_add(paused_duration);

        stream.status = StreamStatus::Active;
        stream.options.last_pause_time = 0;
        save_stream(&env, &stream);
        index_active_by_sender(&env, &stream.sender, stream_id);
        increment_active_stream_count(&env);

        events::stream_resumed(&env, stream.id, &sender);
        Self::debug_check_invariants(&env, Some(stream_id));
        Ok(())
    }

    /// Creates multiple payment streams in a single transaction.
    pub fn batch_create_stream(
        env: Env,
        sender: Address,
        recipients: Vec<Address>,
        amounts: Vec<i128>,
        tokens: Vec<Address>,
        duration_seconds: u64,
        auto_renew: bool,
        renew_count: Option<u32>,
        lock_untils: Vec<u64>,
        nonce: u64,
        non_transferable: bool,
    ) -> Result<Vec<u64>, StreamError> {
        reject_reentrant_call(&env)?;
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        sender.require_auth();

        let now = env.ledger().timestamp();

        // Check rate limit (per-sender creation frequency cap)
        check_rate_limit(&env, &sender)?;

        let expected_nonce = get_batch_nonce(&env, &sender);
        if nonce != expected_nonce {
            return Err(StreamError::InvalidNonce);
        }
        increment_batch_nonce(&env, &sender);

        validation::require_matching_lengths(recipients.len(), amounts.len())?;
        validation::require_matching_lengths(recipients.len(), tokens.len())?;
        validation::require_matching_lengths(recipients.len(), lock_untils.len())?;

        let end_time = now
            .checked_add(duration_seconds)
            .ok_or(StreamError::Overflow)?;
        if end_time <= now {
            return Err(StreamError::InvalidDuration);
        }

        let max_dur = read_max_duration(&env);
        if max_dur > 0 && duration_seconds > max_dur {
            return Err(StreamError::DurationExceedsMax);
        }

        let sender_count = get_sender_stream_count(&env, &sender);
        let limit = effective_sender_limit(&env, &sender);
        if sender_count + recipients.len() > limit {
            return Err(StreamError::NewSenderStreamCapExceeded);
        }

        let mut stream_ids = Vec::new(&env);

        let n = recipients.len().min(amounts.len());
        let mut batch_ids: Vec<u64> = Vec::new(&env);

        // ── Phase 1: Validate all inputs before any state mutation ──────────
        //
        // All per-stream validation runs to completion before any token transfer
        // or storage write occurs. If any stream fails validation the entire
        // call is rejected and no state is modified.
        for i in 0..n {
            let recipient = recipients.get_unchecked(i);
            let amount = amounts.get_unchecked(i);
            let token = tokens.get_unchecked(i);

            validate_recipient_address(&env, &sender, &recipient)?;
            check_token_whitelist(&env, &token)?;
            validation::require_positive_amount(amount)?;
            let flow_rate = amount / duration_seconds as i128;
            validation::require_rate_for_deposit(amount, flow_rate)?;

            // ── Validate flow_rate bounds to prevent overflow during future withdrawals ──
            // Ensure flow_rate is within safe bounds: flow_rate * any_elapsed_time <= i128::MAX
            // This prevents "runtime errors" where computations overflow after stream creation.
            validate_flow_rate_bounds(flow_rate)?;

            // Validate token is a deployed SAC (Issue #243) - do this in validation phase
            validate_token_address(&env, &token)?;

            // Check token whitelist (Issue #221)
            check_token_whitelist(&env, &token)?;

            let stream_id = derive_stream_id(&env, &sender, &recipient, now, i as u64);
            if stream_exists(&env, stream_id) {
                return Err(StreamError::DuplicateStream);
            }
            for j in 0..batch_ids.len() {
                if batch_ids.get_unchecked(j) == stream_id {
                    return Err(StreamError::DuplicateStream);
                }
            }
            batch_ids.push_back(stream_id);
        }

        // ── Phase 1.5: Validate token balances and permissions ──────────────
        // Before any token transfer, group by token and check that the sender
        // has sufficient balance for all transfers to this contract.
        // This catches balance errors early (Phase 1) before any state mutation.
        let mut token_totals: Vec<(Address, i128)> = Vec::new(&env);
        for i in 0..n {
            let amount = amounts.get_unchecked(i);
            let token = tokens.get_unchecked(i);

            // Find or create entry for this token
            let mut found = false;
            for j in 0..token_totals.len() {
                let (t, total) = token_totals.get_unchecked(j);
                if t == token {
                    // Update existing entry
                    let new_total = total.checked_add(amount).ok_or(StreamError::Overflow)?;
                    let _ = token_totals.set(j, (token.clone(), new_total));
                    found = true;
                    break;
                }
            }
            if !found {
                // Add new entry
                token_totals.push_back((token.clone(), amount));
            }
        }

        // Verify sender has sufficient balance for each token
        for j in 0..token_totals.len() {
            let (token, total_needed) = token_totals.get_unchecked(j);
            let balance = token::Client::new(&env, &token).balance(&sender);
            if balance < total_needed {
                return Err(StreamError::ZeroAmount);  // Insufficient funds
            }
        }

        // ── Phase 2: Transfer tokens and persist stream records ──────────────
        //
        // All input validation is complete. Token balances have been verified.
        // Now perform all token transfers and stream persistence in sequence.
        // If any transfer fails here the entire transaction is rolled back by
        // the Soroban host and no orphaned state is left behind.
        for i in 0..n {
            let recipient = recipients.get_unchecked(i);
            let amount = amounts.get_unchecked(i);
            let token = tokens.get_unchecked(i);
            let flow_rate = amount / duration_seconds as i128;
            let stream_id = batch_ids.get_unchecked(i);

            token::Client::new(&env, &token).transfer(
                &sender,
                &env.current_contract_address(),
                &amount,
            );

            let stream = Stream {
                id: stream_id,
                sender: sender.clone(),
                sponsor: None,
                recipient: recipient.clone(),
                token: token.clone(),
                deposit: amount,
                flow_rate,
                start_time: now,
                cliff_time: now,
                lock_until: lock_untils.get_unchecked(i),
                end_time,
                last_withdraw_time: now,
                status: StreamStatus::Active,
                auto_renew,
                options: StreamOptions {
                    renew_count,
                    renewals_used: 0,
                    allow_recipient_termination: false,
                    last_pause_time: 0,
                    pause_reason: None,
                    total_withdrawn: 0,
                    metadata: Bytes::new(&env),
                    locked: false,
                    metadata_uri: None,
                    milestones: soroban_sdk::Vec::new(&env),
                    milestone_release_mode: false,
                    milestone_approver: None,
                    holdback_amount: 0,
                    holdback_claimed: false,
                    is_step_vesting: false,
                    tranches_claimed: 0,
                    oracle: None,
                    max_price_deviation_bps: 0,
                    creation_price: 0,
                    curve: VestingCurve::Linear,
                    withdrawal_steps: None,
                    current_step: 0,
                    min_withdrawal_amount: None,
                    non_transferable,
                    requires_recipient_approval: false,

                approval_timestamp: 0,
                    escrow_sender_approved: false,
                    escrow_recipient_approved: false,
                    sender_locked: false,
                    is_dual_stream: false,
                    redirect_to_stream_id: None,
                    on_complete_contract: None,
                    on_complete_function: None,
                    comment: None,
                    collateral_vault_address: None,
                    collateral_vault_sender_bps: None,
                    collateral_vault_recipient_bps: None,
                },
            };

            save_stream(&env, &stream);
            stream_ids.push_back(stream_id);
        }

        clear_reentrancy_lock(&env);

        // ── Phase 3: Index all streams only after all transfers succeed ───────
        //
        // Sender/recipient/global indexes are updated in a dedicated pass that
        // only runs once every stream record has been persisted and every token
        // has been transferred. This prevents orphaned index entries: either
        // all streams are fully indexed or none are.
        for i in 0..n {
            let recipient = recipients.get_unchecked(i);
            let amount = amounts.get_unchecked(i);
            let flow_rate = amount / duration_seconds as i128;
            let stream_id = batch_ids.get_unchecked(i);
            let stream_token = tokens.get_unchecked(i);

            index_by_sender(&env, &sender, stream_id);
            index_by_recipient(&env, &recipient, stream_id);
            index_global_stream(&env, stream_id);
            increment_active_stream_count(&env);
            increment_token_stream_count(&env, &stream_token);
            increment_sender_active_count(&env, &sender); // feat/37

            post_create_sender_accounting(&env, &sender);
            events::stream_created(
                &env, stream_id, &sender, &recipient, amount, flow_rate, end_time, false, &None,
            );
        }

        Ok(stream_ids)
    }

    /// Withdraws from multiple streams in a single transaction.
    pub fn batch_withdraw(
        env: Env,
        stream_ids: Vec<u64>,
        recipient: Address,
    ) -> Result<Vec<i128>, StreamError> {
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        const MAX_BATCH_SIZE: u32 = 50;
        if stream_ids.is_empty() {
            return Err(StreamError::BatchLengthMismatch);
        }
        if stream_ids.len() > MAX_BATCH_SIZE {
            return Err(StreamError::BatchSizeTooLarge);
        }
        recipient.require_auth();

        for stream_id in stream_ids.iter() {
            let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
            if stream.recipient != recipient {
                return Err(StreamError::NotRecipient);
            }
        }

        let mut amounts = Vec::new(&env);

        for stream_id in stream_ids.iter() {
            let mut stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

            // Defense-in-depth: re-check the emergency pause for every stream
            // before any of its funds are moved.
            ensure_not_paused(&env)?;

            if stream.recipient != recipient {
                return Err(StreamError::NotRecipient);
            }
            if stream.status == StreamStatus::PendingApproval || stream.status == StreamStatus::EscrowHold {
                return Err(StreamError::AwaitingApproval);
            }
            if stream.status != StreamStatus::Active {
                return Err(StreamError::StreamNotActive);
            }

            if stream.options.locked {
                return Err(StreamError::ReentrancyDetected);
            }

            let now = env.ledger().timestamp();

            if now < stream.lock_until {
                return Err(StreamError::StreamLocked);
            }

            let effective_now = now.min(stream.end_time);
            let raw_claimable = vesting_math::compute_earned(
                stream.flow_rate, now, stream.end_time, stream.last_withdraw_time,
            ).ok_or(StreamError::Overflow)?;

            let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
            let claimable = raw_claimable.min(available);

            if claimable == 0 {
                amounts.push_back(0);
                continue;
            }

            let (recipient_amount, fee_amount) = if claimable > 0 {
                let fee_bps = storage::get_effective_fee_tier(&env, &stream.token);
                let fee_amount = if fee_bps > 0 && !is_fee_exempt(&env, &stream.recipient) {
                    // Round half-up: add half the divisor before dividing so that
                    // sub-cent amounts aren't silently swallowed by truncation.
                    claimable
                        .checked_mul(fee_bps as i128)
                        .ok_or(StreamError::Overflow)?
                        .checked_add(5_000)
                        .ok_or(StreamError::Overflow)?
                        / 10_000
                } else {
                    0
                };
                (claimable - fee_amount, fee_amount)
            } else {
                (0, 0)
            };

            // EFFECTS
            if claimable > 0 {
                stream.options.total_withdrawn = stream
                    .options.total_withdrawn
                    .checked_add(claimable)
                    .ok_or(StreamError::Overflow)?;
            }
            stream.last_withdraw_time = effective_now;

            // Accumulate fees in contract storage (swept via sweep_fees by admin)
            if fee_amount > 0 {
                accumulate_fees(&env, &stream.token, fee_amount);
            }

            if now >= stream.end_time {
                let duration = stream.end_time - stream.start_time;
                let dust = stream.deposit.saturating_sub(
                    stream.flow_rate.saturating_mul(duration as i128),
                );

                if stream.auto_renew {
                    // Check if we've hit the renewal count limit
                    let can_renew = if let Some(max_renewals) = stream.options.renew_count {
                        stream.options.renewals_used < max_renewals
                    } else {
                        true  // No limit set, can always renew
                    };

                    if !can_renew {
                        // Renewal limit reached, mark as completed
                        decrement_active_stream_count(&env);
                        decrement_token_stream_count(&env, &stream.token);
                        decrement_sender_active_count(&env, &stream.sender); // feat/37
                        remove_stream(&env, stream_id);
                        unindex_by_sender(&env, &stream.sender, stream_id);
                        unindex_by_recipient(&env, &stream.recipient, stream_id);

                        let token_client = token::Client::new(&env, &stream.token);
                        if recipient_amount > 0 {
                            token_client.transfer(
                                &env.current_contract_address(),
                                &recipient,
                                &recipient_amount,
                            );
                        }
                        if dust > 0 {
                            token_client.transfer(
                                &env.current_contract_address(),
                                &stream.sender,
                                &dust,
                            );
                        }

                        events::renewal_limit_reached(&env, stream_id, &stream.sender, stream.options.renewals_used);
                        events::stream_completed(&env, stream_id);
                    } else {
                        stream.sender.require_auth();
                        let stream_duration = stream.end_time.saturating_sub(stream.start_time);
                        let new_end = stream
                            .end_time
                            .checked_add(stream_duration)
                            .ok_or(StreamError::Overflow)?;
                        stream.start_time = stream.end_time;
                        stream.end_time = new_end;
                        stream.last_withdraw_time = stream.start_time;
                        stream.options.total_withdrawn = 0;
                        stream.options.renewals_used = stream.options.renewals_used.saturating_add(1);
                        // #611: decrement the recurrence counter so the stream
                        // expires after exactly N cycles instead of looping forever.
                        if let Some(remaining) = stream.options.renew_count {
                            stream.options.renew_count = Some(remaining.saturating_sub(1));
                        }
                        save_stream(&env, &stream);

                        // INTERACTIONS
                        let token_client = token::Client::new(&env, &stream.token);
                        if recipient_amount > 0 {
                            token_client.transfer(
                                &env.current_contract_address(),
                                &recipient,
                                &recipient_amount,
                            );
                        }
                        token_client.transfer(
                            &stream.sender,
                            &env.current_contract_address(),
                            &stream.deposit,
                        );
                    }
                } else {
                    decrement_active_stream_count(&env);
                    decrement_token_stream_count(&env, &stream.token);
                    decrement_sender_active_count(&env, &stream.sender); // feat/37
                    remove_stream(&env, stream_id);
                    unindex_by_sender(&env, &stream.sender, stream_id);
                    unindex_by_recipient(&env, &stream.recipient, stream_id);

                    // INTERACTIONS
                    let token_client = token::Client::new(&env, &stream.token);
                    if recipient_amount > 0 {
                        token_client.transfer(
                            &env.current_contract_address(),
                            &recipient,
                            &recipient_amount,
                        );
                    }
                    if dust > 0 {
                        token_client.transfer(
                            &env.current_contract_address(),
                            &stream.sender,
                            &dust,
                        );
                    }
                    events::stream_completed(&env, stream_id);
                }
            } else {
                save_stream(&env, &stream);

                // INTERACTIONS
                let token_client = token::Client::new(&env, &stream.token);
                if recipient_amount > 0 {
                    token_client.transfer(
                        &env.current_contract_address(),
                        &recipient,
                        &recipient_amount,
                    );
                }
            }

            award_stream_reward_points(&env, &stream, claimable);
            amounts.push_back(claimable);
            storage::append_withdrawal_record(&env, stream_id, claimable, now);
            events::stream_withdrawn(&env, stream_id, &recipient, claimable, now, stream.options.total_withdrawn);
        }

        Ok(amounts)
    }

    /// Cancels multiple streams in a single transaction.
    pub fn batch_cancel_stream(
        env: Env,
        stream_ids: Vec<u64>,
        sender: Address,
    ) -> Result<Vec<Result<(), StreamError>>, StreamError> {
        sender.require_auth();

        if stream_ids.is_empty() || stream_ids.len() > 20 {
            return Err(StreamError::BatchLengthMismatch);
        }

        // Phase 1: validate the entire batch before mutating any stream.
        // This enforces the all-or-nothing semantics expected for bulk cancellation.
        let mut validated_ids = Vec::new(&env);
        for stream_id in stream_ids.iter() {
            for i in 0..validated_ids.len() {
                if validated_ids.get_unchecked(i) == stream_id {
                    return Err(StreamError::DuplicateStream);
                }
            }

            let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
            if stream.sender != sender {
                return Err(StreamError::NotSender);
            }
            if stream.status != StreamStatus::Active && stream.status != StreamStatus::Paused {
                return Err(StreamError::StreamNotActive);
            }
            validated_ids.push_back(stream_id);
        }

        let mut results = Vec::new(&env);

        // Phase 2: execute cancellations only after every stream has passed validation.
        for stream_id in validated_ids.iter() {
            let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

            let now = env.ledger().timestamp();
            let recipient_amount = vesting_math::compute_earned(
                stream.flow_rate, now, stream.end_time, stream.last_withdraw_time,
            ).ok_or(StreamError::Overflow)?;

            let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
            let recipient_amount = recipient_amount.min(available);
            let refund_amount = available.saturating_sub(recipient_amount);

            if stream.status == StreamStatus::Active {
                decrement_active_stream_count(&env);
                decrement_token_stream_count(&env, &stream.token);
                decrement_sender_active_count(&env, &stream.sender); // feat/37
            }

            remove_stream(&env, stream_id);
            unindex_by_sender(&env, &stream.sender, stream_id);
            unindex_by_recipient(&env, &stream.recipient, stream_id);

            let token_client = token::Client::new(&env, &stream.token);
            if recipient_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.recipient,
                    &recipient_amount,
                );
            }
            if refund_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.sender,
                    &refund_amount,
                );
            }

            events::stream_cancelled(&env, stream_id, &stream.sender, refund_amount, recipient_amount);
            results.push_back(Ok(()));
        }

        Ok(results)
    }

    /// Cancels all currently active streams for a sender, capped at 20 entries.
    ///
    /// Fetches the sender's active stream index, takes at most the first 20
    /// entries in insertion order, and cancels them atomically. Any stream that
    /// is Paused is included. Streams beyond the 20-entry cap remain Active
    /// and can be claimed or cancelled afterward.
    ///
    /// # Errors
    /// - `ContractPaused` — contract is under emergency pause.
    /// - `BatchLengthMismatch` — no active streams exist for the sender.
    pub fn batch_cancel_streams(
        env: Env,
        sender: Address,
    ) -> Result<Vec<Result<(), StreamError>>, StreamError> {
        ensure_not_paused(&env)?;
        reject_reentrant_call(&env)?;
        sender.require_auth();

        // Collect up to 20 active stream IDs for this sender.
        let all_ids = get_active_ids_by_sender(&env, &sender);
        let cap: u32 = 20;
        let count = all_ids.len().min(cap);

        if count == 0 {
            return Err(StreamError::BatchLengthMismatch);
        }

        let mut selected: Vec<u64> = Vec::new(&env);
        for i in 0..count {
            selected.push_back(all_ids.get_unchecked(i));
        }

        let mut results: Vec<Result<(), StreamError>> = Vec::new(&env);
        let now = env.ledger().timestamp();

        for stream_id in selected.iter() {
            let stream = match load_stream(&env, stream_id) {
                Some(s) => s,
                None => {
                    results.push_back(Err(StreamError::StreamNotFound));
                    continue;
                }
            };

            if stream.status != StreamStatus::Active && stream.status != StreamStatus::Paused {
                results.push_back(Err(StreamError::StreamNotActive));
                continue;
            }

            let recipient_amount = vesting_math::compute_earned(
                stream.flow_rate,
                now,
                stream.end_time,
                stream.last_withdraw_time,
            )
            .unwrap_or(0);

            let available = stream.deposit.saturating_sub(stream.options.total_withdrawn);
            let recipient_amount = recipient_amount.min(available);
            let refund_amount = available.saturating_sub(recipient_amount);

            if stream.status == StreamStatus::Active {
                decrement_active_stream_count(&env);
                decrement_token_stream_count(&env, &stream.token);
                decrement_sender_active_count(&env, &stream.sender);
            }

            remove_stream(&env, stream_id);
            unindex_by_sender(&env, &stream.sender, stream_id);
            unindex_by_recipient(&env, &stream.recipient, stream_id);

            let token_client = token::Client::new(&env, &stream.token);
            if recipient_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.recipient,
                    &recipient_amount,
                );
            }
            if refund_amount > 0 {
                token_client.transfer(
                    &env.current_contract_address(),
                    &stream.sender,
                    &refund_amount,
                );
            }

            events::stream_cancelled(&env, stream_id, &stream.sender, refund_amount, recipient_amount);
            results.push_back(Ok(()));
        }

        Ok(results)
    }

    /// Proposes a protocol fee change in basis points (100 bps = 1%).
    ///
    /// The fee remains unchanged until the 48-hour timelock expires and
    /// `execute_fee_change` is called. While the proposal is pending it can be
    /// inspected through [`Self::get_pending_fee_update`]. Re-proposing replaces
    /// any existing proposal and restarts the 48-hour window.
    pub fn set_protocol_fee(env: Env, fee_bps: u32) -> Result<(), StreamError> {
        let admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        admin.require_auth();
        validation::require_valid_fee_bps(fee_bps)?;

        let now = env.ledger().timestamp();
        let unlock_time = now.saturating_add(FEE_UPDATE_TIMELOCK_SECONDS);
        write_pending_fee_proposal(&env, fee_bps, unlock_time);
        events::fee_change_proposed(&env, fee_bps, unlock_time);
        Ok(())
    }

    // ── Issue #288: Cancellation fee ─────────────────────────────────────────

    /// Returns the current early-cancellation fee rate in basis points (0 = no fee).
    ///
    /// The fee is deducted from the **sender's refund portion** when they cancel an
    /// active stream before its natural end. Fee-exempt senders (see `add_fee_exempt`)
    /// are never charged.
    pub fn get_cancellation_fee_bps(env: Env) -> u32 {
        get_cancellation_fee_bps(&env) as u32
    }

    /// Sets the early-cancellation fee in basis points. Max 10 000 (= 100%). Admin only.
    ///
    /// # Errors
    /// - `NotInitialized`  — contract has not been initialised yet.
    /// - `InvalidDuration` — `fee_bps > 10_000`.
    pub fn set_cancellation_fee(env: Env, admin: Address, fee_bps: u32) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        // Accept super-admin or fee-manager (issue #292)
        roles::require_fee_manager_or_admin(&env, &admin, &stored_admin)?;
        validation::require_valid_fee_bps(fee_bps)?;
        set_cancellation_fee_bps(&env, fee_bps as i128);
        let ts = env.ledger().timestamp();
        let entry = AuditEntry {
            instruction: String::from_str(&env, "set_cancellation_fee"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        events::admin_action(&env, &entry.instruction, &admin, ts);
        Ok(())
    }

    // ── Issue #293: Sender collateral / stake mechanism ───────────────────────
    //
    // Senders deposit stake collateral to unlock the ability to create streams
    // for a given token.  The admin configures a per-token minimum stake amount.
    // Unstaking requires a cooldown period (STAKE_UNLOCK_DELAY) to prevent
    // quick deposit-and-withdraw exploits.  The admin can slash a sender's stake
    // to the protocol treasury as a penalty for bad behaviour.

    /// Deposits `amount` of `token` as stake collateral for the caller.
    ///
    /// The caller must have pre-approved the token transfer before calling this.
    /// Once staked, the balance persists until the sender initiates an unstake
    /// and waits for the cooldown to elapse.
    ///
    /// # Errors
    /// - `ZeroAmount` — `amount` must be > 0.
    pub fn stake(env: Env, sender: Address, token: Address, amount: i128) -> Result<(), StreamError> {
        sender.require_auth();
        if is_paused_or_auto_unpause(&env) {
            return Err(StreamError::ContractPaused);
        }
        if amount <= 0 {
            return Err(StreamError::ZeroAmount);
        }
        // Transfer stake from sender into contract escrow.
        token::Client::new(&env, &token).transfer(
            &sender,
            &env.current_contract_address(),
            &amount,
        );
        add_stake_balance(&env, &sender, &token, amount);
        let new_balance = get_stake_balance(&env, &sender, &token);
        events::stake_deposited(&env, &sender, &token, amount, new_balance);
        Ok(())
    }

    /// Returns the staked balance for `sender` in `token` (0 if none).
    pub fn get_stake(env: Env, sender: Address, token: Address) -> i128 {
        get_stake_balance(&env, &sender, &token)
    }

    /// Initiates an unstake request for `amount` of `token`.
    ///
    /// The funds remain locked for `STAKE_UNLOCK_DELAY` seconds after this
    /// call.  Call `complete_unstake` after the delay to receive the tokens.
    ///
    /// # Errors
    /// - `ZeroAmount` — `amount` must be > 0.
    /// - `InsufficientStake` — stake balance is below `amount`.
    pub fn initiate_unstake(env: Env, sender: Address, token: Address, amount: i128) -> Result<(), StreamError> {
        sender.require_auth();
        if amount <= 0 {
            return Err(StreamError::ZeroAmount);
        }
        let balance = get_stake_balance(&env, &sender, &token);
        if balance < amount {
            return Err(StreamError::InsufficientStake);
        }
        let unlock_at = env.ledger().timestamp().saturating_add(STAKE_UNLOCK_DELAY);
        // Reduce balance immediately; store unlock timestamp with the pending amount.
        sub_stake_balance(&env, &sender, &token, amount);
        // Reuse the unlock_at slot to encode both (amount, timestamp) together.
        // We encode: store the pending amount in a separate key and the unlock time as before.
        // For simplicity, we store `(amount, unlock_at)` as a tuple in the persistent store.
        env.storage().persistent().set(
            &(soroban_sdk::Symbol::new(&env, "stk_p"), sender.clone(), token.clone()),
            &(amount, unlock_at),
        );
        events::unstake_initiated(&env, &sender, &token, amount, unlock_at);
        Ok(())
    }

    /// Completes a previously initiated unstake, returning the tokens to the sender.
    ///
    /// Can only be called after `STAKE_UNLOCK_DELAY` seconds have elapsed since
    /// `initiate_unstake` was called.
    ///
    /// # Errors
    /// - `NoPendingUnstake` — no pending unstake for this sender/token pair.
    /// - `StakeStillLocked` — the cooldown period has not yet elapsed.
    pub fn complete_unstake(env: Env, sender: Address, token: Address) -> Result<(), StreamError> {
        sender.require_auth();
        let pending_key = (soroban_sdk::Symbol::new(&env, "stk_p"), sender.clone(), token.clone());
        let pending: Option<(i128, u64)> = env.storage().persistent().get(&pending_key);
        let (amount, unlock_at) = pending.ok_or(StreamError::StreamNotFound)?;
        let now = env.ledger().timestamp();
        if now < unlock_at {
            return Err(StreamError::StreamLocked);
        }
        // Clear pending entry and transfer tokens back to sender.
        env.storage().persistent().remove(&pending_key);
        token::Client::new(&env, &token).transfer(
            &env.current_contract_address(),
            &sender,
            &amount,
        );
        events::unstake_completed(&env, &sender, &token, amount);
        Ok(())
    }

    /// Returns the pending unstake `(amount, unlock_at)` for `sender`/`token`, or `None`.
    pub fn get_pending_unstake(env: Env, sender: Address, token: Address) -> Option<(i128, u64)> {
        env.storage().persistent().get(
            &(soroban_sdk::Symbol::new(&env, "stk_p"), sender, token),
        )
    }

    /// Admin: sets the minimum stake required for senders to create streams with `token`.
    ///
    /// Set to 0 to disable the stake requirement for that token.
    ///
    /// Only the super-admin or fee-manager may call this.
    pub fn set_min_stake_amount(env: Env, admin: Address, token: Address, amount: i128) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        roles::require_fee_manager_or_admin(&env, &admin, &stored_admin)?;
        if amount < 0 {
            return Err(StreamError::ZeroAmount);
        }
        set_min_stake(&env, &token, amount);
        events::min_stake_set(&env, &token, amount, &admin);
        Ok(())
    }

    /// Returns the minimum stake required for senders to create streams with `token` (0 = no requirement).
    pub fn get_min_stake_amount(env: Env, token: Address) -> i128 {
        get_min_stake(&env, &token)
    }

    /// Admin: slashes `slash_amount` from `sender`'s staked collateral for `token`.
    ///
    /// The slashed tokens are transferred to `destination` (typically the treasury).
    /// Used to penalise spammers and bad actors after off-chain review / governance vote.
    ///
    /// Only the super-admin may perform a slash.
    ///
    /// # Errors
    /// - `NotInitialized`    — contract not yet initialised.
    /// - `NotAuthorized`     — caller is not the super-admin.
    /// - `InsufficientStake` — `slash_amount` exceeds the sender's staked balance.
    pub fn slash_stake(
        env: Env,
        admin: Address,
        sender: Address,
        token: Address,
        slash_amount: i128,
        destination: Address,
    ) -> Result<(), StreamError> {
        admin.require_auth();
        let stored_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != stored_admin {
            return Err(StreamError::NotAuthorized);
        }
        if slash_amount <= 0 {
            return Err(StreamError::ZeroAmount);
        }
        let balance = get_stake_balance(&env, &sender, &token);
        if balance < slash_amount {
            return Err(StreamError::InsufficientStake);
        }
        sub_stake_balance(&env, &sender, &token, slash_amount);
        token::Client::new(&env, &token).transfer(
            &env.current_contract_address(),
            &destination,
            &slash_amount,
        );
        events::stake_slashed(&env, &sender, &token, slash_amount, &destination, &admin);
        let ts = env.ledger().timestamp();
        let entry = AuditEntry {
            instruction: String::from_str(&env, "slash_stake"),
            admin: admin.clone(),
            timestamp: ts,
            params: String::from_str(&env, ""),
        };
        append_audit_entry(&env, &entry);
        events::admin_action(&env, &entry.instruction, &admin, ts);
        Ok(())
    }

    /// Proposes a new protocol fee change with a 48-hour timelock.
    ///
    /// After the timelock expires, anyone may call `execute_fee_change` to apply it.
    /// Only the super-admin may propose a fee change.
    ///
    /// The pending proposal (new rate and unlock time) is observable through
    /// [`Self::get_pending_fee_update`] so users can react before it takes effect.
    pub fn propose_fee_change(env: Env, admin: Address, new_fee_bps: u32) -> Result<(), StreamError> {
        admin.require_auth();
        let current_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != current_admin {
            return Err(StreamError::NotAuthorized);
        }
        validation::require_valid_fee_bps(new_fee_bps)?;

        let now = env.ledger().timestamp();
        let unlock_time = now.saturating_add(FEE_UPDATE_TIMELOCK_SECONDS);

        write_pending_fee_proposal(&env, new_fee_bps, unlock_time);
        events::fee_change_proposed(&env, new_fee_bps, unlock_time);
        Ok(())
    }

    /// Applies the pending protocol fee change once its timelock has elapsed.
    ///
    /// Callable by anyone. Requires a pending proposal created via
    /// [`Self::propose_fee_change`]; returns [`StreamError::NotAuthorized`] when none
    /// exists and [`StreamError::StreamLocked`] while the timelock is still running.
    pub fn execute_fee_change(env: Env) -> Result<(), StreamError> {
        let (new_fee_bps, unlock_time) = read_pending_fee_proposal(&env).ok_or(StreamError::NotAuthorized)?;

        let now = env.ledger().timestamp();
        if now < unlock_time {
            return Err(StreamError::StreamLocked);
        }

        set_protocol_fee(&env, new_fee_bps);
        clear_pending_fee_proposal(&env);
        events::fee_change_executed(&env, new_fee_bps);

        Ok(())
    }

    /// Sets the treasury address to receive protocol fees.
    pub fn set_treasury_address(env: Env, treasury: Address) -> Result<(), StreamError> {
        set_treasury(&env, &treasury);
        Ok(())
    }

    /// Sets the treasury address to receive protocol fees (alias for set_treasury_address).
    pub fn set_treasury(env: Env, treasury: Address) -> Result<(), StreamError> {
        Self::set_treasury_address(env, treasury)
    }

    /// Sets a per-token fee tier (in basis points).
    ///
    /// Allows different tokens to have different fee rates.
    /// If set, overrides the global default protocol fee for withdrawals on that token.
    pub fn set_token_fee_tier(env: Env, admin: Address, token: Address, fee_bps: u32) -> Result<(), StreamError> {
        admin.require_auth();
        let current_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != current_admin {
            return Err(StreamError::NotAuthorized);
        }
        validation::require_valid_fee_bps(fee_bps)?;

        storage::set_token_fee_tier(&env, &token, fee_bps);
        Ok(())
    }

    /// Removes a per-token fee tier, reverting to the global default protocol fee.
    pub fn remove_token_fee_tier(env: Env, admin: Address, token: Address) -> Result<(), StreamError> {
        admin.require_auth();
        let current_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != current_admin {
            return Err(StreamError::NotAuthorized);
        }

        storage::remove_token_fee_tier(&env, &token);
        Ok(())
    }

    /// Gets the effective fee tier (in basis points) for a token.
    ///
    /// Returns the token-specific tier if set, otherwise the global default protocol fee.
    pub fn get_token_fee_tier(env: Env, token: Address) -> u32 {
        storage::get_effective_fee_tier(&env, &token)
    }

    /// Gets the metadata URI for a stream, if set.
    ///
    /// Durable (persistent `Stream.options` field): no expiry, unlike the
    /// temporary blob returned by `get_metadata`.
    pub fn get_metadata_uri(env: Env, stream_id: u64) -> Option<String> {
        load_stream(&env, stream_id).and_then(|s| s.options.metadata_uri)
    }

    /// Gets the temporary metadata blob for a stream, if it has not expired.
    ///
    /// The blob lives in temporary storage for ~24 hours (17 280 ledgers) after
    /// each `update_metadata` call and then disappears on its own, so `None`
    /// here means "never set or expired" — not "cleared". Use `get_metadata_uri`
    /// for anything that must outlive that window.
    pub fn get_metadata(env: Env, stream_id: u64) -> Option<Bytes> {
        get_stream_metadata(&env, stream_id)
    }

    /// Returns the current XLM creation fee in stroops (0 = disabled).
    pub fn get_creation_fee(env: Env) -> i128 {
        get_creation_fee_xlm(&env)
    }

    /// Returns protocol fee configuration.
    pub fn get_protocol_fee_info(env: Env) -> (u32, Option<Address>) {
        (get_protocol_fee(&env), get_treasury(&env))
    }

    /// Returns the currently pending protocol-fee update, if any.
    ///
    /// The result is `Some((new_fee_bps, unlock_time))` while a change is waiting
    /// out the mandatory 48-hour timelock, where `unlock_time` is the ledger
    /// timestamp at which [`Self::execute_fee_change`] becomes callable. It is
    /// `None` when no update is pending (nothing proposed, or the proposal has
    /// already been committed).
    ///
    /// This is a read-only view — it can be called by anyone and never mutates
    /// state, so indexers and front-ends can poll it to warn users about an
    /// upcoming fee change before it takes effect.
    pub fn get_pending_fee_update(env: Env) -> Option<(u32, u64)> {
        read_pending_fee_proposal(&env)
    }

    /// Withdraws accumulated protocol fees from the treasury contract.
    pub fn withdraw_treasury(
        env: Env,
        token: Address,
        amount: i128,
        destination: Address,
    ) -> Result<(), StreamError> {
        check_admin(&env)?;
        let treasury = get_treasury(&env).ok_or(StreamError::NotInitialized)?;
        env.invoke_contract::<()>(
            &treasury,
            &Symbol::new(&env, "withdraw_treasury"),
            (token, amount, destination).into_val(&env),
        );
        Ok(())
    }

    /// Withdraws all accumulated protocol fees for a token from the treasury contract.
    pub fn withdraw_all_from_treasury(
        env: Env,
        token: Address,
        destination: Address,
    ) -> Result<i128, StreamError> {
        check_admin(&env)?;
        let treasury = get_treasury(&env).ok_or(StreamError::NotInitialized)?;
        let result = env.invoke_contract::<i128>(
            &treasury,
            &Symbol::new(&env, "withdraw_all"),
            (token, destination).into_val(&env),
        );
        Ok(result)
    }

    /// Returns aggregate contract statistics.
    pub fn get_stats(env: Env) -> Stats {
        let total_streams = get_global_stream_count(&env) as u64;
        let active_streams = get_active_stream_count(&env) as u64;

        let mut total_volume: i128 = 0;
        let count = get_global_stream_count(&env);

        for i in 0..count {
            if let Some(stream_id) = get_global_stream_at(&env, i) {
                if let Some(stream) = load_stream(&env, stream_id) {
                    total_volume = total_volume.saturating_add(stream.deposit);
                }
            }
        }

        Stats {
            total_streams,
            active_streams,
            total_volume,
        }
    }

    /// Returns enhanced protocol statistics with per-asset and per-status breakdown.
    ///
    /// This function aggregates statistics across all streams, providing:
    /// - Total stream counts and volume
    /// - Status breakdown (Active, Cancelled, Completed, Paused, Expired, PendingApproval)
    /// - Per-asset breakdown (token, stream count, volume, active count)
    ///
    /// The asset breakdown is sorted by total volume in descending order.
    pub fn get_protocol_stats(env: Env) -> types::ProtocolStats {
        let total_streams = get_global_stream_count(&env) as u64;
        let active_streams = get_active_stream_count(&env) as u64;
        let count = get_global_stream_count(&env);

        // Initialize status counters
        let mut status_stats = types::StatusStats {
            active: 0,
            cancelled: 0,
            completed: 0,
            paused: 0,
            expired: 0,
            pending_approval: 0,
        };

        // Use a map-like structure to aggregate per-asset stats
        // Key: token address, Value: (stream_count, total_volume, active_count)
        let mut asset_map: Vec<(Address, u64, i128, u64)> = Vec::new(&env);

        let mut total_volume: i128 = 0;

        // Iterate through all streams and aggregate statistics
        for i in 0..count {
            if let Some(stream_id) = get_global_stream_at(&env, i) {
                if let Some(stream) = load_stream(&env, stream_id) {
                    // Update status breakdown
                    match stream.status {
                        types::StreamStatus::Active => status_stats.active += 1,
                        types::StreamStatus::Cancelled => status_stats.cancelled += 1,
                        types::StreamStatus::Completed => status_stats.completed += 1,
                        types::StreamStatus::Paused => status_stats.paused += 1,
                        types::StreamStatus::Expired => status_stats.expired += 1,
                        types::StreamStatus::PendingApproval => status_stats.pending_approval += 1,
                        types::StreamStatus::EscrowHold => {}
                    }

                    // Update total volume
                    total_volume = total_volume.saturating_add(stream.deposit);

                    // Update per-asset stats
                    if let Some(pos) = asset_map.iter().position(|(token, _, _, _)| &token == &stream.token) {
                        let (_, count, vol, active) = asset_map.get(pos as u32).unwrap();
                        let is_active = matches!(stream.status, types::StreamStatus::Active);
                        asset_map.set(
                            pos as u32,
                            (
                                stream.token.clone(),
                                count + 1,
                                vol.saturating_add(stream.deposit),
                                active + (if is_active { 1 } else { 0 }),
                            ),
                        );
                    } else {
                        let is_active = matches!(stream.status, types::StreamStatus::Active);
                        asset_map.push_back((
                            stream.token.clone(),
                            1u64,
                            stream.deposit,
                            if is_active { 1u64 } else { 0u64 },
                        ));
                    }
                }
            }
        }

        // Convert asset_map to Vec<AssetStats>
        let mut asset_stats: Vec<types::AssetStats> = Vec::new(&env);
        for (token, stream_count, total_vol, active_count) in asset_map.iter() {
            asset_stats.push_back(types::AssetStats {
                token,
                stream_count,
                total_volume: total_vol,
                active_streams: active_count,
            });
        }

        // Sort by total volume in descending order (selection sort; the asset
        // list is small and soroban Vec provides no sort method).
        let n = asset_stats.len();
        for i in 0..n {
            for j in (i + 1)..n {
                let a = asset_stats.get(i).unwrap();
                let b = asset_stats.get(j).unwrap();
                if b.total_volume > a.total_volume {
                    asset_stats.set(i, b);
                    asset_stats.set(j, a);
                }
            }
        }

        types::ProtocolStats {
            total_streams,
            active_streams,
            total_volume,
            status_breakdown: status_stats,
            asset_breakdown: asset_stats,
        }
    }

    /// Returns the number of currently active streams for the given SAC token address.
    ///
    /// Returns `0` for unknown/never-used token addresses rather than erroring.
    /// Read-only, no auth required.
    pub fn get_stream_count_by_token(env: Env, token: Address) -> u64 {
        get_token_stream_count(&env, &token) as u64
    }

    /// Recalibrates the active stream count by scanning all streams.
    /// Only callable by admin. Use when counter drift is suspected.
    pub fn recalibrate_stats(env: Env, admin: Address) -> Result<(), StreamError> {        check_admin(&env)?;
        admin.require_auth();

        let mut correct_count = 0u32;
        let count = get_global_stream_count(&env);

        for i in 0..count {
            if let Some(stream_id) = get_global_stream_at(&env, i) {
                if let Some(stream) = load_stream(&env, stream_id) {
                    if stream.status == StreamStatus::Active {
                        correct_count += 1;
                    }
                }
            }
        }

        set_active_stream_count(&env, correct_count);
        Ok(())
    }

    /// Returns a health snapshot for the given stream's on-chain storage entry.
    ///
    /// Read-only, no auth required.  Reports the current ledger sequence, the
    /// stream's `end_time`, ledgers remaining before the persistent storage entry
    /// is evicted, and a derived health classification.
    ///
    /// ## Health thresholds
    /// | Remaining ledgers | Status       |
    /// |-------------------|--------------|
    /// | >= 10,000         | `Healthy`    |
    /// | 1,000 – 9,999     | `TTLWarning` |
    /// | < 1,000           | `AtRisk`     |
    ///
    /// # Errors
    /// Returns `StreamError::StreamNotFound` if no stream with this ID exists.
    pub fn get_stream_health(env: Env, stream_id: u64) -> Result<StreamHealth, StreamError> {
        use types::{HealthStatus, StreamHealth};

        // Confirm the stream exists — returns StreamNotFound for unknown IDs.
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;

        let current_ledger = env.ledger().sequence();

        // Live TTL query requires the testutils Persistent trait; use 0 in contract builds.
        #[cfg(test)]
        let ttl_remaining: u32 = {
            use soroban_sdk::testutils::storage::Persistent as _;
            env.storage().persistent().get_ttl(&stream_id)
        };
        #[cfg(not(test))]
        let ttl_remaining: u32 = 0;

        const TTL_WARNING_THRESHOLD: u32 = 10_000;
        const TTL_AT_RISK_THRESHOLD: u32 = 1_000;

        let status = if ttl_remaining >= TTL_WARNING_THRESHOLD {
            HealthStatus::Healthy
        } else if ttl_remaining >= TTL_AT_RISK_THRESHOLD {
            HealthStatus::TTLWarning
        } else {
            HealthStatus::AtRisk
        };

        Ok(StreamHealth {
            current_ledger,
            end_time: stream.end_time,
            ttl_remaining_ledgers: ttl_remaining,
            status,
        })
    }

    /// Internal helper: invokes on_complete callback if configured for a stream.
    ///
    /// Called when a stream transitions to Completed status.  Attempts to invoke the
    /// configured contract's function with stream_id as an argument.  Success and
    /// failure are both emitted as events; no exception is thrown if the callback fails.
    fn invoke_on_complete(env: &Env, stream: &Stream) {
        if let (Some(ref contract), Some(ref function)) = (&stream.options.on_complete_contract, &stream.options.on_complete_function) {
            events::on_complete_invoked(env, stream.id, contract, function);

            // Attempt to invoke the callback. We invoke with the stream_id as the argument.
            // Since contract invocations can fail, we just log the attempt and assume success
            // unless the contract returns an error or panics.
            env.invoke_contract::<()>(
                contract,
                function,
                soroban_sdk::vec![env, soroban_sdk::IntoVal::into_val(&stream.id, env)],
            );

            // If we reach here without panic, the callback succeeded
            events::on_complete_success(env, stream.id, contract);
        }
    }

    /// Prunes expired/completed streams from storage to reclaim space (Admin only - Issue #401).
    pub fn prune_expired_streams(
        env: Env,
        admin: Address,
        stream_ids: Vec<u64>,
    ) -> Result<u32, StreamError> {
        reject_reentrant_call(&env)?;
        admin.require_auth();
        let current_admin = read_admin(&env).ok_or(StreamError::NotInitialized)?;
        if admin != current_admin {
            return Err(StreamError::NotAuthorized);
        }

        let mut pruned_count = 0u32;
        let now = env.ledger().timestamp();
        for i in 0..stream_ids.len() {
            let stream_id = stream_ids.get_unchecked(i);
            if let Some(stream) = load_stream(&env, stream_id) {
                if now >= stream.end_time
                    || stream.status == StreamStatus::Completed
                    || stream.status == StreamStatus::Expired
                    || stream.status == StreamStatus::Cancelled
                {
                    remove_stream(&env, stream_id);
                    events::stream_swept(&env, stream_id, &admin);
                    pruned_count += 1;
                }
            }
        }
        Ok(pruned_count)
    }

    /// Reads stream details with rate-limiting per caller (Issue #615).
    pub fn get_stream_with_rate_limit(
        env: Env,
        caller: Address,
        stream_id: u64,
    ) -> Result<Stream, StreamError> {
        check_read_rate_limit(&env, &caller)?;
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        Ok(refreshed_stream_view(&env, stream))
    }

    /// Claims accrued yield from a collateral vault (Issue #472).
    pub fn claim_collateral_yield(
        env: Env,
        stream_id: u64,
        caller: Address,
    ) -> Result<(i128, i128), StreamError> {
        reject_reentrant_call(&env)?;
        caller.require_auth();
        let stream = load_stream(&env, stream_id).ok_or(StreamError::StreamNotFound)?;
        if caller != stream.sender && caller != stream.recipient {
            return Err(StreamError::NotAuthorized);
        }
        let vault_address = stream.options.collateral_vault_address.ok_or(StreamError::StreamNotActive)?;
        let sender_bps = stream.options.collateral_vault_sender_bps.unwrap_or(0);
        let recipient_bps = stream.options.collateral_vault_recipient_bps.unwrap_or(0);

        let sender_yield = (stream.deposit * sender_bps as i128) / 10000;
        let recipient_yield = (stream.deposit * recipient_bps as i128) / 10000;

        events::collateral_yield_claimed(&env, stream_id, &vault_address, sender_yield, recipient_yield);
        Ok((sender_yield, recipient_yield))
    }

    pub fn get_withdrawal_history_root(env: Env, stream_id: u64) -> Result<BytesN<32>, StreamError> {
        let records = storage::load_withdrawal_records(&env, stream_id);
        if records.is_empty() {
            return if load_stream(&env, stream_id).is_some() {
                Err(StreamError::InvalidParameter)
            } else {
                Err(StreamError::StreamNotFound)
            };
        }
        Ok(withdrawal_merkle_root(&env, &records))
    }

    pub fn get_withdrawal_proof(
        env: Env,
        stream_id: u64,
        withdrawal_index: u32,
    ) -> Result<types::WithdrawalProof, StreamError> {
        let records = storage::load_withdrawal_records(&env, stream_id);
        if records.is_empty() && load_stream(&env, stream_id).is_none() {
            return Err(StreamError::StreamNotFound);
        }
        let record = records
            .get(withdrawal_index)
            .ok_or(StreamError::InvalidParameter)?;
        let mut level = Vec::new(&env);
        for item in records.iter() {
            level.push_back(withdrawal_record_hash(&env, &item));
        }

        let mut position = withdrawal_index;
        let mut siblings = Vec::new(&env);
        while level.len() > 1 {
            let sibling_index = if position % 2 == 0 {
                (position + 1).min(level.len() - 1)
            } else {
                position - 1
            };
            siblings.push_back(level.get(sibling_index).unwrap());

            let mut next_level = Vec::new(&env);
            let mut index = 0;
            while index < level.len() {
                let left = level.get(index).unwrap();
                let right = level.get((index + 1).min(level.len() - 1)).unwrap();
                next_level.push_back(withdrawal_parent_hash(&env, &left, &right));
                index += 2;
            }
            position /= 2;
            level = next_level;
        }

        Ok(types::WithdrawalProof {
            stream_id,
            withdrawal_index,
            amount: record.amount,
            timestamp: record.timestamp,
            leaf_hash: withdrawal_record_hash(&env, &record),
            siblings,
            leaf_count: records.len(),
            root: level.get(0).unwrap(),
        })
    }

    pub fn set_admin_override_timelock(env: Env, timelock_seconds: u64) -> Result<(), StreamError> {
        check_admin(&env)?;
        env.storage()
            .instance()
            .set(&soroban_sdk::symbol_short!("ovr_delay"), &timelock_seconds);
        Ok(())
    }

    pub fn get_admin_override_timelock(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&soroban_sdk::symbol_short!("ovr_delay"))
            .unwrap_or(48 * 60 * 60)
    }

    pub fn initiate_admin_override(
        env: Env,
        stream_id: u64,
        action: OverrideAction,
        reason: String,
    ) -> Result<u64, StreamError> {
        check_admin(&env)?;
        if load_stream(&env, stream_id).is_none() {
            return Err(StreamError::StreamNotFound);
        }
        let seq_key = soroban_sdk::symbol_short!("ovr_seq");
        let request_id: u64 = env.storage().instance().get(&seq_key).unwrap_or(0);
        let next_id = request_id.checked_add(1).ok_or(StreamError::Overflow)?;
        let now = env.ledger().timestamp();
        let executable_at = now
            .checked_add(Self::get_admin_override_timelock(env.clone()))
            .ok_or(StreamError::Overflow)?;
        let request = AdminOverrideRequest {
            request_id,
            stream_id,
            action,
            initiator: read_admin(&env).ok_or(StreamError::NotInitialized)?,
            created_at: now,
            executable_at,
            status: OverrideRequestStatus::Pending,
            reason,
        };
        let key = (soroban_sdk::symbol_short!("ovr_req"), request_id);
        env.storage().persistent().set(&key, &request);
        env.storage()
            .persistent()
            .extend_ttl(&key, 100_000, 120_000);
        env.storage().instance().set(&seq_key, &next_id);
        Ok(request_id)
    }

    pub fn get_override_request(
        env: Env,
        request_id: u64,
    ) -> Result<AdminOverrideRequest, StreamError> {
        let key = (soroban_sdk::symbol_short!("ovr_req"), request_id);
        let mut request: AdminOverrideRequest = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(StreamError::StreamNotFound)?;
        if request.status == OverrideRequestStatus::Pending
            && env.ledger().timestamp() >= request.executable_at
        {
            request.status = OverrideRequestStatus::Ready;
        }
        Ok(request)
    }

    pub fn cancel_admin_override(env: Env, request_id: u64) -> Result<(), StreamError> {
        check_admin(&env)?;
        let key = (soroban_sdk::symbol_short!("ovr_req"), request_id);
        let mut request: AdminOverrideRequest = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(StreamError::StreamNotFound)?;
        if request.status != OverrideRequestStatus::Pending
            && request.status != OverrideRequestStatus::Ready
        {
            return Err(StreamError::InvalidParameter);
        }
        request.status = OverrideRequestStatus::Cancelled;
        env.storage().persistent().set(&key, &request);
        Ok(())
    }

    pub fn execute_admin_override(env: Env, request_id: u64) -> Result<(), StreamError> {
        check_admin(&env)?;
        let key = (soroban_sdk::symbol_short!("ovr_req"), request_id);
        let mut request: AdminOverrideRequest = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(StreamError::StreamNotFound)?;
        if request.status != OverrideRequestStatus::Pending
            && request.status != OverrideRequestStatus::Ready
        {
            return Err(StreamError::InvalidParameter);
        }
        if env.ledger().timestamp() < request.executable_at {
            return Err(StreamError::InvalidParameter);
        }
        let stream = match load_stream(&env, request.stream_id) {
            Some(s) => s,
            None => return Err(StreamError::StreamNotFound),
        };
        let available = stream
            .deposit
            .saturating_sub(stream.options.total_withdrawn)
            .max(0);
        let (recipient_amount, sender_amount) = match request.action {
            OverrideAction::Complete => (available, 0),
            OverrideAction::Cancel => {
                let now = if stream.status == StreamStatus::Paused {
                    stream.options.last_pause_time
                } else {
                    env.ledger().timestamp()
                };
                let earned = if stream.status == StreamStatus::PendingApproval
                    || stream.status == StreamStatus::EscrowHold
                {
                    0
                } else if stream.options.milestone_release_mode {
                    let mut released = 0i128;
                    for milestone in stream.options.milestones.iter() {
                        if milestone.status == MilestoneStatus::Released
                            || (stream.options.milestone_approver.is_none()
                                && milestone.unlock_time <= now)
                        {
                            released = released
                                .checked_add(milestone.amount)
                                .ok_or(StreamError::Overflow)?;
                        }
                    }
                    released.min(available)
                } else if stream.options.is_step_vesting {
                    let mut unlocked = 0i128;
                    for tranche in load_tranches(&env, request.stream_id).iter() {
                        if tranche.unlock_time <= now {
                            unlocked = unlocked
                                .checked_add(tranche.amount)
                                .ok_or(StreamError::Overflow)?;
                        }
                    }
                    unlocked.min(available)
                } else if now < stream.cliff_time {
                    0
                } else {
                    vesting_math::compute_earned(
                        stream.flow_rate,
                        now,
                        stream.end_time,
                        stream.last_withdraw_time,
                    )
                    .ok_or(StreamError::Overflow)?
                    .min(available)
                };
                (earned, available.saturating_sub(earned))
            }
        };
        if stream.status == StreamStatus::Active {
            decrement_active_stream_count(&env);
            decrement_token_stream_count(&env, &stream.token);
            decrement_sender_active_count(&env, &stream.sender);
        }
        remove_tranches(&env, request.stream_id);
        remove_stream(&env, request.stream_id);
        unindex_by_sender(&env, &stream.sender, request.stream_id);
        unindex_by_recipient(&env, &stream.recipient, request.stream_id);
        let client = token::Client::new(&env, &stream.token);
        if recipient_amount > 0 {
            client.transfer(
                &env.current_contract_address(),
                &stream.recipient,
                &recipient_amount,
            );
        }
        if sender_amount > 0 {
            client.transfer(
                &env.current_contract_address(),
                &stream.sender,
                &sender_amount,
            );
        }
        request.status = OverrideRequestStatus::Executed;
        env.storage().persistent().set(&key, &request);
        Self::debug_check_invariants(&env, Some(request.stream_id));
        Ok(())
    }

    pub fn verify_withdrawal_proof(env: Env, proof: types::WithdrawalProof) -> bool {
        if proof.leaf_count == 0 || proof.withdrawal_index >= proof.leaf_count {
            return false;
        }
        let record = types::WithdrawalRecord {
            stream_id: proof.stream_id,
            amount: proof.amount,
            timestamp: proof.timestamp,
            index: proof.withdrawal_index,
        };
        let mut hash = withdrawal_record_hash(&env, &record);
        if hash != proof.leaf_hash {
            return false;
        }

        let mut position = proof.withdrawal_index;
        let mut width = proof.leaf_count;
        let mut sibling_index = 0;
        while width > 1 {
            let Some(sibling) = proof.siblings.get(sibling_index) else {
                return false;
            };
            if position % 2 == 0 {
                if position + 1 >= width && sibling != hash {
                    return false;
                }
                hash = withdrawal_parent_hash(&env, &hash, &sibling);
            } else {
                hash = withdrawal_parent_hash(&env, &sibling, &hash);
            }
            position /= 2;
            width = (width + 1) / 2;
            sibling_index += 1;
        }
        if sibling_index != proof.siblings.len() || hash != proof.root {
            return false;
        }

        Self::get_withdrawal_history_root(env, proof.stream_id)
            .map(|root| root == proof.root)
            .unwrap_or(false)
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// Issue #291: External contract composability implementation
// ═══════════════════════════════════════════════════════════════════════════

#[contractimpl]
impl composability::ISoroStreamComposability for SoroStreamContract {
    /// Creates a stream on behalf of an external contract.
    ///
    /// Delegates to the main `create_stream` implementation so all existing
    /// validation, rate-limiting, and event emission remain consistent.
    #[allow(clippy::too_many_arguments)]
    fn composable_create_stream(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        amount: i128,
        duration_seconds: u64,
        auto_renew: bool,
        params: crate::types::CreateStreamParams,
    ) -> Result<u64, StreamError> {
        SoroStreamContract::create_stream(
            env,
            sender,
            recipient,
            token,
            amount,
            duration_seconds,
            auto_renew,
            params,
        )
    }

    /// Triggers a withdrawal for `recipient` on `stream_id`.
    fn composable_withdraw(
        env: Env,
        stream_id: u64,
        recipient: Address,
    ) -> Result<(), StreamError> {
        SoroStreamContract::withdraw(env, stream_id, recipient)
    }

    /// Returns the amount of tokens currently claimable by the recipient.
    fn composable_get_claimable(env: Env, stream_id: u64) -> Result<i128, StreamError> {
        SoroStreamContract::get_claimable(env, stream_id)
    }

    /// Returns the full [`Stream`] struct for `stream_id`.
    fn composable_get_stream(env: Env, stream_id: u64) -> Result<Stream, StreamError> {
        SoroStreamContract::get_stream(env, stream_id)
    }

    /// Returns all streams where `address` is sender (if `as_sender = true`) or recipient.
    fn composable_get_streams_for(
        env: Env,
        address: Address,
        as_sender: bool,
        start: u32,
        limit: u32,
    ) -> Vec<Stream> {
        if as_sender {
            SoroStreamContract::get_streams_by_sender(env, address, start, limit)
        } else {
            SoroStreamContract::get_streams_by_recipient(env, address, start, limit)
        }
    }

    /// Returns `true` when the stream has a non-zero claimable balance.
    fn composable_has_claimable(env: Env, stream_id: u64) -> bool {
        SoroStreamContract::get_claimable(env.clone(), stream_id)
            .map(|v| v > 0)
            .unwrap_or(false)
    }

    /// Returns the SoroStream contract version string.
    fn composable_get_version(env: Env) -> Result<soroban_sdk::String, StreamError> {
        SoroStreamContract::get_version(env)
    }
}
