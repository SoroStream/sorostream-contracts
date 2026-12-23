//! # SoroStream Contract Interface
//!
//! Defines the formal trait interface for the SoroStream payment streaming contract.
//! The `#[contractclient]` attribute generates a type-safe SDK client struct.

use soroban_sdk::{contractclient, Address, Bytes, BytesN, Env, String, Symbol, Vec};

use crate::errors::StreamError;
use crate::types::{AdminOverrideRequest, AuditEntry, CreateStreamOptions, OverrideAction, ProtocolStats, Stats, Stream, StreamHealth, StreamOptions, StreamQueryFilter, StreamTransition, VestingCurve, VestingTranche, WithdrawalProof};

#[contractclient(name = "SoroStreamClient")]
pub trait SoroStreamInterface {
    fn initialize(env: Env, admin: Address, version: String) -> Result<(), StreamError>;
    fn initialize_roles(
        env: Env,
        admin: Address,
        version: String,
        fee_admin: Option<Address>,
        emergency_admin: Option<Address>,
        token_admin: Option<Address>,
    ) -> Result<(), StreamError>;
    fn get_admin(env: Env) -> Result<Address, StreamError>;
    fn get_version(env: Env) -> Result<String, StreamError>;
    fn set_admin(env: Env, new_admin: Address) -> Result<(), StreamError>;
    fn set_fee_admin(env: Env, admin: Address, fee_admin: Address) -> Result<(), StreamError>;
    fn transfer_fee_manager_role(env: Env, admin: Address, old_holder: Address, new_holder: Address) -> Result<(), StreamError>;
    fn get_fee_admin(env: Env) -> Option<Address>;
    fn set_emergency_admin(env: Env, admin: Address, emergency_admin: Address) -> Result<(), StreamError>;
    fn transfer_emergency_pause_role(env: Env, admin: Address, old_holder: Address, new_holder: Address) -> Result<(), StreamError>;
    fn get_emergency_admin(env: Env) -> Option<Address>;
    fn transfer_analytics_role(env: Env, admin: Address, old_holder: Address, new_holder: Address) -> Result<(), StreamError>;
    fn set_token_admin(env: Env, admin: Address, token_admin: Address) -> Result<(), StreamError>;
    fn transfer_token_admin_role(env: Env, admin: Address, old_holder: Address, new_holder: Address) -> Result<(), StreamError>;
    fn get_token_admin(env: Env) -> Option<Address>;
    fn emergency_pause(env: Env) -> Result<(), StreamError>;
    fn emergency_resume(env: Env) -> Result<(), StreamError>;
    fn is_paused(env: Env) -> bool;
    fn upgrade(env: Env, new_wasm_hash: BytesN<32>) -> Result<(), StreamError>;
    fn set_max_streams(env: Env, max_streams: u32) -> Result<(), StreamError>;
    fn set_sender_stream_limit(env: Env, sender: Address, limit: u32) -> Result<(), StreamError>;

    fn create_stream(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        amount: i128,
        duration_seconds: u64,
        auto_renew: bool,
        lock_until: u64,
        options: CreateStreamOptions,
    ) -> Result<u64, StreamError>;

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
    ) -> Result<u64, StreamError>;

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
    ) -> Result<u64, StreamError>;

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
    ) -> Result<u64, StreamError>;

    /// Creates a stream with timestamp-gated milestones (tranches).
    /// Each milestone automatically unlocks at its unlock_time without requiring sender approval.
    fn create_stream_with_milestones(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        deposit: i128,
        milestones: Vec<(i128, u64, BytesN<32>)>,  // (amount, unlock_time, description_hash)
        nonce: u64,
        lock_until: u64,
        allow_recipient_termination: bool,
    ) -> Result<u64, StreamError>;

    /// Creates a stream whose zero flow rate is unlocked one milestone at a time
    /// by the configured oracle or multisig address.
    fn create_stream_with_approval(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        deposit: i128,
        milestones: Vec<(i128, BytesN<32>)>,  // (amount, description_hash)
        nonce: u64,
        lock_until: u64,
        allow_recipient_termination: bool,
        approver: Address,
    ) -> Result<u64, StreamError>;

    fn register_federation(env: Env, admin: Address, federation_name: String, stellar_address: Address) -> Result<(), StreamError>;
    fn unregister_federation(env: Env, admin: Address, federation_name: String) -> Result<(), StreamError>;
    fn resolve_federation(env: Env, federation_name: String) -> Result<Address, StreamError>;

    fn release_holdback(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError>;
    fn claw_back_holdback(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError>;
    fn clawback_stream(env: Env, stream_id: u64, issuer: Address) -> Result<(), StreamError>;

    fn set_withdrawal_cooldown(env: Env, admin: Address, cooldown_seconds: u64) -> Result<(), StreamError>;
    fn set_whitelist_enabled(env: Env, admin: Address, enabled: bool) -> Result<(), StreamError>;
    fn add_to_whitelist(env: Env, admin: Address, recipient: Address) -> Result<(), StreamError>;
    fn remove_from_whitelist(env: Env, admin: Address, recipient: Address) -> Result<(), StreamError>;

    /// Sets whether the recipient allowlist is enabled globally.
    ///
    /// When enabled and a stream is created with `enforce_recipient_allowlist = true`,
    /// the recipient must be on the allowlist. Admin only.
    ///
    /// Note: This is distinct from the stream creation whitelist (for general compliance).
    /// The recipient allowlist is for per-stream enforcement scenarios.
    fn set_recipient_allowlist_enabled(env: Env, admin: Address, enabled: bool) -> Result<(), StreamError>;

    /// Returns whether the recipient allowlist is currently enabled.
    fn is_recipient_allowlist_enabled(env: Env) -> bool;

    /// Adds a recipient address to the allowlist for regulated stream creation.
    ///
    /// Only the admin may call this. Once added, this address can receive streams
    /// that have `enforce_recipient_allowlist = true`.
    fn add_to_recipient_allowlist(env: Env, admin: Address, recipient: Address) -> Result<(), StreamError>;

    /// Removes a recipient address from the allowlist.
    ///
    /// Only the admin may call this. After removal, this address cannot receive
    /// new streams with `enforce_recipient_allowlist = true`.
    fn remove_from_recipient_allowlist(env: Env, admin: Address, recipient: Address) -> Result<(), StreamError>;

    /// Returns whether a recipient is on the allowlist.
    fn is_recipient_allowed(env: Env, recipient: Address) -> bool;

    /// Attaches an ephemeral metadata blob to a stream (see `get_metadata`
    /// for why this is separate from the metadata URI).
    ///
    /// The blob is written to Soroban **temporary** storage with a TTL of
    /// 17 280 ledgers (~24 hours at 5 s/ledger) and is capped at 256 bytes.
    /// Each call restarts the window. Once it elapses the blob is gone on its
    /// own: there is no explicit clear, and `get_metadata` simply reports
    /// `None`. Intended for short-lived context that consumers should stop
    /// reading after a day (invoice references, session hints, ops notes).
    fn update_metadata(env: Env, sender: Address, stream_id: u64, metadata: Bytes) -> Result<(), StreamError>;
    /// Returns the temporary metadata blob attached to a stream, or `None` if
    /// it was never set or its ~24-hour window has elapsed.
    ///
    /// # Why does the contract have two metadata mechanisms?
    ///
    /// SoroStream deliberately keeps two parallel, differently-expiring
    /// metadata channels, because they answer different questions:
    ///
    /// * **`get_metadata` / `update_metadata` — ephemeral blob.** A
    ///   256-byte payload in *temporary* storage that self-destructs after
    ///   ~24 hours (17 280 ledgers). It is never written into the stream
    ///   record, so it costs no persistent rent while alive and needs no
    ///   cleanup: expiry *is* the lifecycle. The contract cannot extend it
    ///   past the window — re-attaching restarts the 24 hours. This is the
    ///   right channel for data whose absence after a day is meaningful
    ///   (a "pending invoice" flag that must not be trusted a week later).
    ///
    /// * **`get_metadata_uri` / `update_metadata_uri` — durable pointer.**
    ///   An `Option<String>` (≤ 128 bytes) stored inside the persistent
    ///   `Stream.options` record. It never expires; it changes only when the
    ///   sender changes it, and it survives TTL bumps, pauses, and renewals
    ///   for as long as the stream record exists. This is the right channel
    ///   for stable off-chain pointers (IPFS/Arweave/HTTPS URLs) that an
    ///   indexer must resolve for the stream's whole life.
    ///
    /// Consequences integrators must code against: `get_metadata` returning
    /// `None` after ~24 h is **normal expiry, not an error or a clear** —
    /// re-read `get_metadata_uri` for anything durable; and a non-`None`
    /// `get_metadata` is only as fresh as the last `update_metadata` call,
    /// never older than 24 hours. The two channels are independent: writing
    /// one never reads, writes, or invalidates the other.
    fn get_metadata(env: Env, stream_id: u64) -> Option<Bytes>;
    fn cancel_auto_renew(env: Env, sender: Address, stream_id: u64) -> Result<(), StreamError>;

    /// Activates a stream that was created with escrow_hold = true.
    ///
    /// Transitions the stream from EscrowHold to Active state, enabling token flow.
    /// Only the sender may call this. No-op if the stream is not in EscrowHold state.
    fn activate_stream(env: Env, stream_id: u64, sender: Address) -> Result<(), StreamError>;

    /// Approves escrow release for a stream placed in `EscrowHold`.
    ///
    /// Once both sender and recipient have called this method, the stream moves
    /// from `EscrowHold` to `Active` and vesting begins from the approval time.
    fn approve_release(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError>;

    fn withdraw(env: Env, stream_id: u64, recipient: Address) -> Result<(), StreamError>;
    fn get_withdrawal_proof(
        env: Env,
        stream_id: u64,
        withdrawal_index: u32,
    ) -> Result<WithdrawalProof, StreamError>;
    fn get_withdrawal_history_root(env: Env, stream_id: u64) -> Result<BytesN<32>, StreamError>;
    fn verify_withdrawal_proof(env: Env, proof: WithdrawalProof) -> bool;

    fn partial_withdraw(
        env: Env,
        stream_id: u64,
        amount: i128,
        caller: Address,
    ) -> Result<(), StreamError>;

    /// Clones an existing active stream into a new stream.
    ///
    /// For a pure clone (no overrides) the new stream continues the source at
    /// the same flow rate for the source's remaining duration and is funded
    /// with the source's remaining unstreamed balance rather than its original
    /// deposit, so a clone created mid-stream cannot over-pay.
    ///
    /// # Override semantics (issues #1174)
    ///
    /// `rate_override` and `duration_override` are independent and authoritative:
    /// when *either* is supplied the clone's deposit is computed as exactly
    /// `rate_override_or_source_rate * duration_override_or_remaining_duration`
    /// (and only falls back to the source rate/remaining duration for the
    /// operand that was not overridden). The source stream's own
    /// `deposit / flow_rate` relationship is never inherited in that case, so a
    /// clone with `rate_override = 2_500` and `duration_override = 200` is
    /// funded with exactly `500_000` stroops regardless of the source's deposit,
    /// with no rounding drift: `deposit == flow_rate * (end_time - start_time)`.
    fn clone_stream(
        env: Env,
        source_stream_id: u64,
        caller: Address,
        recipient_override: Option<Address>,
        token_override: Option<Address>,
        rate_override: Option<i128>,
        duration_override: Option<u64>,
    ) -> Result<u64, StreamError>;
    /// Cancels a stream outright: no continuation stream is created and the
    /// unstreamed remainder is refunded to the sender (or refund recipient).
    ///
    /// Returns `()` because there is no follow-on stream to reference — the
    /// stream id passed in is permanently `Cancelled`. Compare with
    /// [`Self::partial_cancel_stream`], which does spawn a continuation stream
    /// and therefore returns its id.
    fn cancel_stream(env: Env, stream_id: u64, sender: Address) -> Result<(), StreamError>;
    fn stop_stream(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError>;
    fn transfer_sender(env: Env, stream_id: u64, current_sender: Address, new_sender: Address) -> Result<(), StreamError>;
    fn transfer_recipient(env: Env, stream_id: u64, current_recipient: Address, new_recipient: Address) -> Result<(), StreamError>;
    /// Partially cancels a stream, refunding `cancel_amount` of the unstreamed
    /// remainder to the refund recipient and restarting the leftover balance as
    /// a brand-new stream.
    ///
    /// # Return value (issue #1175)
    ///
    /// The returned `u64` is **the stream id of the newly created continuation
    /// stream**, *not* a refunded token amount. Token amounts in this codebase
    /// are `i128`; this `u64` is an id, so `Ok(id)` can be fed straight back
    /// into `get_stream`/`withdraw`. The refunded `cancel_amount` itself is
    /// moved out of the contract as an `i128` token transfer and reported in the
    /// `StreamPartialCancelled` event alongside the continuation's new deposit.
    ///
    /// `cancel_stream` returns `()` because it creates no continuation stream;
    /// this entry point returns `u64` because it does.
    fn partial_cancel_stream(env: Env, stream_id: u64, sender: Address, cancel_amount: i128) -> Result<u64, StreamError>;
    /// Tops up an active stream, extending its end time by
    /// `amount / flow_rate` seconds and increasing its deposit by the rounded
    /// `amount`.
    ///
    /// `token` must equal the token the stream was created with: streams hold a
    /// single-token deposit/claimable ledger, so topping up with a different
    /// token would credit the stream's `deposit` and `end_time` in one asset
    /// while the escrow, claims, and refunds settle in another. A mismatch is
    /// rejected with [`StreamError::InvalidDuration`] *before* any transfer, so
    /// no state or balance changes (issue #1176).
    fn top_up(env: Env, stream_id: u64, sender: Address, token: Address, amount: i128) -> Result<(), StreamError>;

    /// Adds funds to multiple streams atomically in a single transaction.
    ///
    /// All-or-none: if any individual top-up would fail, the entire batch is
    /// rejected and no state is modified. Maximum 20 entries per call.
    ///
    /// # Parameters
    /// - `sender`         — must be the sender (or delegate) of every stream.
    /// - `token`          — all streams in the batch must use this token.
    /// - `stream_amounts` — `Vec<(stream_id, amount)>` pairs; max 20 entries.
    ///
    /// # Errors
    /// - `ContractPaused`, `StreamNotFound`, `NotAuthorized`, `StreamNotActive`,
    ///   `StreamPaused`, `ZeroAmount`, `Overflow`, `BatchLengthMismatch`
    fn batch_top_up_streams(
        env: Env,
        sender: Address,
        token: Address,
        stream_amounts: Vec<(u64, i128)>,
    ) -> Result<(), StreamError>;
    
    /// Updates the token-per-second flow rate of an active stream.
    ///
    /// Unlike [`SoroStreamInterface::modify_flow_rate`], this function does **not**
    /// immediately transfer accrued tokens to the recipient. It settles the accrued
    /// balance internally — advancing `total_withdrawn` and `last_withdraw_time`
    /// without performing a token transfer — then adjusts `deposit` and `end_time`
    /// so the remaining balance streams at the new rate. Use this for mid-stream
    /// budget adjustments that should not trigger a recipient payout.
    ///
    /// Returns `()` on success.
    ///
    /// # Errors
    /// - `StreamNotFound` — stream does not exist.
    /// - `NotSender` — caller is not the stream sender.
    /// - `StreamNotActive` — stream is not in Active state.
    /// - `ZeroFlowRate` — `new_rate` is zero or negative.
    /// - `InsufficientBalance` — insufficient remaining balance for the new rate.
    /// - `Overflow` — arithmetic overflow during calculations.
    fn update_stream_rate(env: Env, stream_id: u64, sender: Address, new_rate: i128) -> Result<(), StreamError>;
    fn update_stream(env: Env, stream_id: u64, new_flow_rate: i128, new_end_time: u64) -> Result<(), StreamError>;
    /// Modifies the flow rate of an active linear stream and **immediately pays
    /// the recipient** their accrued balance at the old rate.
    ///
    /// Unlike [`SoroStreamInterface::update_stream_rate`], which settles accrued
    /// tokens internally without a token transfer, this function transfers the
    /// entire accrued balance to the recipient (less the protocol fee) at the
    /// moment of the rate change, then recalculates `end_time` from the
    /// remaining balance.
    ///
    /// Returns the new `end_time` as a `u64`:
    ///
    /// ```text
    /// new_end_time = now + ceil(remaining_balance / new_flow_rate)
    /// ```
    ///
    /// # Errors
    /// - `NotSender` — `sender` is not the stream's sender.
    /// - `StreamNotActive` — the stream is not active or has already reached its end time.
    /// - `InvalidParameter` — the stream is not a plain linear stream (step vesting,
    ///   milestones, a non-linear curve, or withdrawal steps are incompatible).
    /// - `InvalidCliff` — the cliff has not been reached yet.
    /// - `StreamLocked` — withdrawals are still locked (`lock_until`).
    /// - `ZeroFlowRate` / `Overflow` — invalid new rate.
    /// - `ZeroAmount` — no balance remains to stream after settlement.
    /// - `DurationExceedsMax` — the recalculated duration exceeds the maximum.
    fn modify_flow_rate(env: Env, stream_id: u64, sender: Address, new_flow_rate: i128) -> Result<u64, StreamError>;
    
    fn recipient_terminate(env: Env, stream_id: u64, recipient: Address) -> Result<(), StreamError>;

    fn get_stream(env: Env, stream_id: u64) -> Result<Stream, StreamError>;
    fn estimate_stream_rent_cost(
        env: Env,
        stream_id: u64,
        rent_rate_stroops_per_kib_per_ledger: i128,
        ledgers: u32,
    ) -> Result<i128, StreamError>;
    /// Returns up to the last 10 persisted lifecycle transitions, oldest first.
    fn get_stream_transitions(env: Env, stream_id: u64) -> Result<Vec<StreamTransition>, StreamError>;
    fn get_all_stream_ids(env: Env, start: u32, limit: u32) -> Vec<u64>;
    /// Returns the amount the recipient could withdraw *right now*: the gross
    /// amount accrued since the last claim **minus everything already
    /// withdrawn** (`total_withdrawn`), capped by the deposit that is still
    /// undistributed (issues #1178).
    ///
    /// This is the *net-of-claims* figure — after a partial withdrawal it drops
    /// back to (roughly) zero and then regrows from `last_withdraw_time`.
    /// See [`Self::get_accrued_balance`] for the gross counterpart.
    fn get_claimable(env: Env, stream_id: u64) -> Result<i128, StreamError>;
    fn get_stream_earnings_estimate(env: Env, stream_id: u64) -> Result<i128, StreamError>;
    /// Returns the *gross* amount accrued to the stream so far, **ignoring
    /// prior withdrawals** (issues #1178).
    ///
    /// Whereas [`Self::get_claimable`] answers "how much can I take out now?"
    /// (net of `total_withdrawn`, measured from `last_withdraw_time`), this
    /// answers "how much has vested overall?" (measured from `start_time`).
    /// The two agree exactly until the first withdrawal, after which — as long
    /// as the escrow cap has not bound — `get_accrued_balance == get_claimable
    /// + total_withdrawn`. The result is still capped by the deposit that is
    /// still undistributed (`deposit - total_withdrawn`) so it can never
    /// promise more than the escrow can still pay out; streams that are neither
    /// `Active` nor `Paused` return `0`. `recipient` is accepted for interface
    /// compatibility and is not used — accrual is a property of the stream.
    fn get_accrued_balance(env: Env, stream_id: u64, recipient: Address) -> Result<i128, StreamError>;
    fn is_participant(env: Env, stream_id: u64, address: Address) -> Result<bool, StreamError>;
    fn get_streams_by_sender(env: Env, sender: Address, start: u32, limit: u32) -> Vec<Stream>;
    fn get_streams_by_recipient(env: Env, recipient: Address, start: u32, limit: u32) -> Vec<Stream>;
    fn get_streams_by_tag(env: Env, sender: Address, tag: String, start: u32, limit: u32) -> Vec<Stream>;
    fn set_stream_tag(env: Env, stream_id: u64, sender: Address, tag: Option<String>) -> Result<(), StreamError>;
    fn get_active_streams_by_sender(env: Env, sender: Address) -> Vec<Stream>;
    /// Returns active stream IDs for a sender using the on-chain active index.
    fn get_active_stream_ids_by_sender(env: Env, sender: Address) -> Vec<u64>;
    fn get_active_streams_by_recipient(env: Env, recipient: Address) -> Vec<Stream>;
    fn query_streams(env: Env, filter: StreamQueryFilter, start: u32, limit: u32) -> Vec<Stream>;
    fn simulate_claimable(env: Env, stream_id: u64, query_time: u64) -> Result<i128, StreamError>;

    /// Pauses an active stream and optionally records a reason of at most 256 bytes.
    /// The latest reason remains available from `get_stream` after resuming.
    fn pause_stream(
        env: Env,
        stream_id: u64,
        sender: Address,
        reason: Option<String>,
    ) -> Result<(), StreamError>;
    fn resume_stream(env: Env, stream_id: u64, sender: Address) -> Result<(), StreamError>;

    fn batch_create_stream(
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
    ) -> Result<Vec<u64>, StreamError>;
    fn get_nonce(env: Env, sender: Address) -> u64;
    fn split_stream_with_schedules(
        env: Env,
        stream_id: u64,
        sender: Address,
        recipients: Vec<Address>,
        amounts: Vec<i128>,
        flow_rates: Vec<i128>,
        end_times: Vec<u64>,
        nonce: u64,
    ) -> Result<Vec<u64>, StreamError>;
    fn batch_withdraw(env: Env, stream_ids: Vec<u64>, recipient: Address) -> Result<Vec<i128>, StreamError>;
    fn batch_cancel_stream(env: Env, stream_ids: Vec<u64>, sender: Address) -> Result<Vec<Result<(), StreamError>>, StreamError>;
    /// Cancels all currently active streams for a sender, capped at 20 entries.
    fn batch_cancel_streams(env: Env, sender: Address) -> Result<Vec<Result<(), StreamError>>, StreamError>;

    fn set_protocol_fee(env: Env, fee_bps: u32) -> Result<(), StreamError>;
    fn propose_fee_change(env: Env, admin: Address, new_fee_bps: u32) -> Result<(), StreamError>;
    fn execute_fee_change(env: Env) -> Result<(), StreamError>;

    /// Returns the pending protocol-fee update as `(new_fee_bps, unlock_time)`,
    /// or `None` when no change is waiting out the 48-hour timelock.
    fn get_pending_fee_update(env: Env) -> Option<(u32, u64)>;
    fn set_treasury_address(env: Env, treasury: Address) -> Result<(), StreamError>;
    fn set_treasury(env: Env, treasury: Address) -> Result<(), StreamError>;
    fn get_protocol_fee_info(env: Env) -> (u32, Option<Address>);
    fn get_stats(env: Env) -> Stats;
    fn get_protocol_stats(env: Env) -> ProtocolStats;
    fn recalibrate_stats(env: Env, admin: Address) -> Result<(), StreamError>;

    /// Returns the total number of non-expired (active) streams across the protocol.
    ///
    /// Incremented on stream creation; decremented on cancellation / expiry.
    /// Returns a `u64` for dashboard metrics and protocol health monitoring.
    fn get_active_stream_count(env: Env) -> u64;

    fn min_duration(env: Env) -> u64;
    fn set_min_duration(env: Env, admin: Address, seconds: u64);
    fn max_duration(env: Env) -> u64;
    fn set_max_duration(env: Env, admin: Address, seconds: u64);

    /// Returns the maximum allowed future start-time offset in seconds (default: 365 days).
    fn max_future_start_offset(env: Env) -> u64;

    /// Sets the maximum allowed future start-time offset in seconds.
    /// Only the admin may call this.
    fn set_max_future_start_offset(env: Env, admin: Address, offset_seconds: u64);

    /// Creates a payment stream with a caller-supplied `start_time`.
    ///
    /// `start_time` must satisfy `now <= start_time <= now + max_future_start_offset`.
    /// Returns [`StreamError::InvalidStartTime`] for past timestamps and
    /// [`StreamError::StartTimeTooFar`] when the offset limit is exceeded.
    #[allow(clippy::too_many_arguments)]
    fn create_stream_scheduled(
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
        lock_until: u64,
        allow_recipient_termination: bool,
        holdback_amount: i128,
        on_complete_contract: Option<Address>,
        on_complete_function: Option<Symbol>,
        escrow_hold: bool,
    ) -> Result<u64, StreamError>;

    /// Runs a one-time migration step after a WASM upgrade. Admin-gated and idempotent.
    fn migrate(env: Env, from_version: String, to_version: String) -> Result<(), StreamError>;
    fn get_admin_log(env: Env) -> Vec<AuditEntry>;
    fn archive_stream(env: Env, stream_id: u64, caller: Address) -> Result<(), StreamError>;
    fn mark_expired(env: Env, stream_id: u64) -> Result<(), StreamError>;
    fn bump_stream_ttl(env: Env, stream_id: u64) -> Result<(), StreamError>;

    // ── Issue #300: Instance TTL ────────────────────────────────────────────

    fn set_max_streams_per_token(env: Env, max: u32) -> Result<(), StreamError>;
    fn get_max_streams_per_token(env: Env) -> u32;

    // ── Per-asset maximum deposit limit ──────────────────────────────────────

    /// Sets the maximum deposit amount for a single stream using a specific token.
    /// Setting to 0 disables the limit for that token. Admin only.
    fn set_max_deposit_per_token(env: Env, token: Address, max_deposit: i128) -> Result<(), StreamError>;

    /// Returns the maximum deposit amount for a single stream using the given token.
    /// Returns 0 if no limit is set (unlimited).
    fn get_max_deposit_per_token(env: Env, token: Address) -> i128;

    // ── Issue #284: Address blocklist ───────────────────────────────────────

    fn add_to_blocklist(env: Env, addr: Address) -> Result<(), StreamError>;
    fn remove_from_blocklist(env: Env, addr: Address) -> Result<(), StreamError>;
    fn is_blocked(env: Env, addr: Address) -> bool;

    // ── Issue #282: Grace period & recovery ─────────────────────────────────

    fn set_grace_period_ledgers(env: Env, ledgers: u32) -> Result<(), StreamError>;
    fn get_grace_period_ledgers(env: Env) -> u32;
    fn recover_expired(env: Env, stream_id: u64, sender: Address) -> Result<(), StreamError>;
    fn sweep_expired(env: Env, stream_ids: Vec<u64>) -> Result<(), StreamError>;

    fn add_fee_exempt(env: Env, addr: Address) -> Result<(), StreamError>;
    fn remove_fee_exempt(env: Env, addr: Address) -> Result<(), StreamError>;
    fn is_fee_exempt(env: Env, addr: Address) -> bool;
    fn get_fees_collected(env: Env, token: Address) -> i128;
    /// Transfers all accumulated `token` fees to `destination` and resets the counter.
    ///
    /// Uses a plain `token.transfer`, **not** `treasury.deposit()`. When `destination`
    /// happens to be the treasury contract's address, the tokens physically arrive at
    /// the treasury, but the treasury's internal per-token balance
    /// (`treasury.get_balance`) is **not** updated — stream-contract fees bypass
    /// treasury's balance-tracking entirely unless followed by an explicit
    /// `treasury.deposit(token, amount)`.
    fn sweep_fees(env: Env, token: Address, destination: Address) -> Result<(), StreamError>;

    /// Returns the reward points accumulated by an address (issue #516).
    fn get_reward_points(env: Env, address: Address) -> i128;

    /// Returns the pending stream-creation fee discount (bps) for an address.
    fn get_fee_discount(env: Env, address: Address) -> u32;

    /// Redeems reward points for a discount on the caller's next stream creation.
    fn redeem_points(env: Env, caller: Address, points: i128) -> Result<u32, StreamError>;

    fn set_guardian(env: Env, guardian: Address) -> Result<(), StreamError>;
    fn get_guardian(env: Env) -> Option<Address>;
    fn set_governance(env: Env, governance: Address) -> Result<(), StreamError>;
    fn get_governance(env: Env) -> Option<Address>;
    fn pause(env: Env, guardian: Address) -> Result<(), StreamError>;
    fn unpause(env: Env, governance: Address) -> Result<(), StreamError>;
    fn get_pause_expiry(env: Env) -> u64;

    fn set_creation_fee(env: Env, fee: i128, xlm_token: Address) -> Result<(), StreamError>;
    fn get_creation_fee(env: Env) -> i128;

    fn set_token_fee_tier(env: Env, admin: Address, token: Address, fee_bps: u32) -> Result<(), StreamError>;
    fn remove_token_fee_tier(env: Env, admin: Address, token: Address) -> Result<(), StreamError>;
    fn get_token_fee_tier(env: Env, token: Address) -> u32;

    /// Returns the durable metadata URI attached to a stream, if one is set.
    ///
    /// Unlike `get_metadata` (the ~24-hour temporary blob), this value is part
    /// of the persistent `Stream.options` record: it never expires on its own
    /// and only changes when the sender calls `update_metadata_uri`. See the
    /// "Why does the contract have two metadata mechanisms?" note on
    /// `get_metadata`.
    fn get_metadata_uri(env: Env, stream_id: u64) -> Option<String>;
    /// Sets, replaces (`Some`) or clears (`None`) the durable metadata URI.
    ///
    /// Stored in the persistent stream record with no expiry — `None` passed
    /// here is the only way the URI disappears. Distinct from `update_metadata`,
    /// whose blob self-destructs after ~24 hours.
    fn update_metadata_uri(env: Env, stream_id: u64, sender: Address, new_uri: Option<String>) -> Result<(), StreamError>;
    /// Releases one milestone on a sender-gated stream, making its funds
    /// claimable. Requires `milestone_approver` to be unset (`None`); streams
    /// gated by an approver must use `approve_milestone` instead.
    ///
    /// Emits the distinctly-named `MilestoneReleased` event — never
    /// `MilestoneApproved` — so indexers can tell "released by the sender"
    /// apart from "approved by the oracle/multisig approver" even though both
    /// transitions leave the milestone in the same `Released` state.
    fn release_milestone(env: Env, stream_id: u64, milestone_index: u32, sender: Address) -> Result<(), StreamError>;
    /// Approves one pending milestone on an approver-gated stream (the
    /// configured `milestone_approver` only).
    ///
    /// Emits the distinctly-named `MilestoneApproved` event — never
    /// `MilestoneReleased` — so indexers can tell "the approver signed this
    /// milestone off" apart from "the sender released it", even though both
    /// transitions leave the milestone in the same `Released` state.
    fn approve_milestone(env: Env, stream_id: u64, milestone_id: u32, approver: Address) -> Result<(), StreamError>;

    fn set_delegate(env: Env, sender: Address, stream_id: u64, delegate: Address) -> Result<(), StreamError>;
    fn revoke_delegate(env: Env, sender: Address, stream_id: u64) -> Result<(), StreamError>;
    fn get_delegate(env: Env, stream_id: u64) -> Option<Address>;
    fn delegate_stream(env: Env, stream_id: u64, delegate_address: Address) -> Result<(), StreamError>;
    fn get_recipient_delegate(env: Env, stream_id: u64) -> Option<Address>;

    /// Sets the sliding-window size for the per-sender rate limit, in **ledgers**.
    /// Default: 720 ledgers (~1 hour at 5 s/ledger). Only admin may call this.
    fn set_rate_limit_window(env: Env, admin: Address, window_ledgers: u32) -> Result<(), StreamError>;
    /// Sets the maximum number of streams a sender may create within one window.
    /// Default: 20. Only admin may call this.
    fn set_rate_limit_max(env: Env, admin: Address, max_creations: u32) -> Result<(), StreamError>;
    /// Exempts an address from all rate limiting. Only admin may call this.
    fn add_rate_limit_exempt(env: Env, admin: Address, address: Address) -> Result<(), StreamError>;
    /// Removes a rate-limit exemption. Only admin may call this.
    fn remove_rate_limit_exempt(env: Env, admin: Address, address: Address) -> Result<(), StreamError>;
    /// Returns the number of stream creations the sender may still perform in the current window.
    /// Returns `u32::MAX` for exempt addresses.
    fn remaining_quota(env: Env, address: Address) -> u32;

    fn set_token_whitelist_enabled(env: Env, admin: Address, enabled: bool) -> Result<(), StreamError>;
    fn add_token_to_whitelist(env: Env, admin: Address, token: Address) -> Result<(), StreamError>;
    fn remove_token_from_whitelist(env: Env, admin: Address, token: Address) -> Result<(), StreamError>;

    fn set_slippage_params(env: Env, sender: Address, stream_id: u64, reference_price: i128, max_slippage_bps: u32) -> Result<(), StreamError>;

    // ── Feature (a): StreamExpiryWarning ─────────────────────────────────────

    /// Sets the expiry warning window in ledgers. Only admin may call this.
    ///
    /// A `StreamExpiryWarning` event is emitted once per stream during the first
    /// interaction (withdraw, cancel, top_up) that occurs within `window_ledgers`
    /// ledgers of the stream's `end_time`. Default: 17280 (~24 h at 5 s/ledger).
    ///
    /// # Errors
    /// - `InvalidExpiryWindow` if `window_ledgers == 0`.
    fn set_expiry_warning_window(env: Env, window_ledgers: u32) -> Result<(), StreamError>;

    /// Returns the current expiry warning window in ledgers.
    fn get_expiry_warning_window(env: Env) -> u32;

    // ── Feature (b): Sender reputation cap ───────────────────────────────────

    /// Sets the stream cap applied to new (un-promoted) senders. Only admin may call this.
    ///
    /// Senders whose lifetime stream count is below `get_sender_promotion_threshold()`
    /// are limited to at most `cap` concurrent active streams.
    fn set_new_sender_stream_cap(env: Env, cap: u32) -> Result<(), StreamError>;

    /// Returns the current new-sender stream cap.
    fn get_new_sender_stream_cap(env: Env) -> u32;

    /// Sets the promotion threshold. Once a sender's lifetime count reaches this
    /// value the new-sender cap is permanently lifted. Only admin may call this.
    fn set_sender_promotion_threshold(env: Env, threshold: u32) -> Result<(), StreamError>;

    /// Returns the current sender promotion threshold.
    fn get_sender_promotion_threshold(env: Env) -> u32;

    /// Returns the total number of streams ever created by `sender` (lifetime count).
    fn get_sender_lifetime_count(env: Env, sender: Address) -> u32;

    /// Returns `true` if `sender` has crossed the promotion threshold.
    fn is_sender_promoted(env: Env, sender: Address) -> bool;

    // ── Feature (c): Stream redirect ─────────────────────────────────────────

    /// Sets a redirect target for a stream. Only the recipient may call this.
    ///
    /// When a redirect is active, `withdraw` calls will top-up `target_stream_id`
    /// instead of transferring tokens directly to the recipient.
    ///
    /// # Errors
    /// - `NotRecipient` — caller is not this stream's recipient.
    /// - `StreamNotFound` — target stream does not exist.
    /// - `NotAuthorized` — target stream's recipient differs from this stream's.
    /// - `CircularRedirect` — setting this redirect would create a cycle.
    fn set_redirect(env: Env, stream_id: u64, target_stream_id: u64, recipient: Address) -> Result<(), StreamError>;

    /// Clears the redirect target for a stream. Only the recipient may call this.
    fn clear_redirect(env: Env, stream_id: u64, recipient: Address) -> Result<(), StreamError>;

    /// Returns the redirect target stream ID for a stream, if set.
    fn get_redirect(env: Env, stream_id: u64) -> Option<u64>;

    // ── Feature (d): Dual-token streams ──────────────────────────────────────

    /// Creates a dual-token payment stream under a single stream ID.
    ///
    /// Both `token1`/`amount1` and `token2`/`amount2` are locked and vested in lockstep
    /// with the same `start_time`, `end_time`, and cliff. A single `withdraw` distributes
    /// both tokens proportionally. A single `cancel_stream` refunds both.
    ///
    /// # Errors
    /// - `ZeroAmount` if either amount <= 0.
    /// - `ZeroFlowRate` if either `amount / duration_seconds` rounds to 0.
    /// - Standard errors from `create_stream` also apply.
    fn create_dual_stream(
        env: Env,
        sender: Address,
        recipient: Address,
        token1: Address,
        amount1: i128,
        token2: Address,
        amount2: i128,
        duration_seconds: u64,
        cliff_seconds: u64,
        nonce: u64,
        lock_until: u64,
        allow_recipient_termination: bool,
    ) -> Result<u64, StreamError>;

    /// Returns a health snapshot for the given stream's on-chain storage entry.
    ///
    /// This is a read-only instruction — no auth required, callable by anyone.
    /// It reports the current ledger, the stream's `end_time`, the number of
    /// ledgers remaining before the persistent storage entry is evicted, and a
    /// derived health classification.
    ///
    /// ## Health thresholds
    /// | Remaining ledgers | Status       |
    /// |-------------------|--------------|
    /// | >= 10,000         | `Healthy`    |
    /// | 1,000 – 9,999     | `TTLWarning` |
    /// | < 1,000           | `AtRisk`     |
    ///
    /// # Parameters
    /// * `stream_id` - The ID of the stream to inspect.
    ///
    /// # Returns
    /// A [`StreamHealth`] struct containing the health snapshot.
    ///
    /// # Errors
    /// Returns `StreamError::StreamNotFound` if no stream with this ID exists.
    fn get_stream_health(env: Env, stream_id: u64) -> Result<StreamHealth, StreamError>;

    // ── Admin Override: Dispute Resolution ────────────────────────────────────

    /// Sets the timelock delay (in seconds) required before admin overrides can be executed.
    /// Only the admin may call this.
    fn set_admin_override_timelock(env: Env, timelock_seconds: u64) -> Result<(), StreamError>;

    /// Returns the current admin override timelock in seconds.
    fn get_admin_override_timelock(env: Env) -> u64;

    /// Initiates an admin override request for a stream (Cancel or Complete).
    /// Requires the mandatory timelock delay before execution.
    /// Only the admin may call this. Returns the request ID.
    fn initiate_admin_override(
        env: Env,
        stream_id: u64,
        action: OverrideAction,
        reason: String,
    ) -> Result<u64, StreamError>;

    /// Executes a previously-initiated admin override request after the timelock has expired.
    /// Only the admin may call this.
    fn execute_admin_override(env: Env, request_id: u64) -> Result<(), StreamError>;

    /// Cancels a pending or ready override request before it is executed.
    fn cancel_admin_override(env: Env, request_id: u64) -> Result<(), StreamError>;

    /// Returns an admin override request by ID.
    fn get_override_request(env: Env, request_id: u64) -> Result<AdminOverrideRequest, StreamError>;

    /// Prunes expired/completed streams from storage to reclaim space (Admin only - Issue #401).
    fn prune_expired_streams(env: Env, admin: Address, stream_ids: Vec<u64>) -> Result<u32, StreamError>;

    /// Reads stream details with rate-limiting per caller (Issue #615).
    fn get_stream_with_rate_limit(env: Env, caller: Address, stream_id: u64) -> Result<Stream, StreamError>;

    /// Claims accrued yield from a collateral vault (Issue #472).
    fn claim_collateral_yield(env: Env, stream_id: u64, caller: Address) -> Result<(i128, i128), StreamError>;
}

