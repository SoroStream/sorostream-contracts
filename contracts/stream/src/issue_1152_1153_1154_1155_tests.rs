//! Tests for issues #1152, #1153, #1154, and #1155.
//!
//! #1152 — `prune_expired_streams` admin-auth check always reads the live
//!         `read_admin` value: a `set_admin` followed immediately by
//!         `prune_expired_streams` with the **new** admin must succeed, while
//!         the old admin is rejected.
//!
//! #1153 — `prune_expired_streams` silently skips stream IDs that do not exist
//!         in storage; the returned `pruned_count` only counts IDs that were
//!         actually found *and* prunable, never the nonexistent ones.
//!
//! #1154 — `get_stream_with_rate_limit`'s per-caller read rate limit is
//!         completely independent from the stream-creation rate limit driven
//!         by `set_rate_limit_window` / `set_rate_limit_max` /
//!         `remaining_quota`.  Exhausting one limiter must not affect the
//!         other.
//!
//! #1155 — `create_stream_with_federation` resolves the recipient through the
//!         same registry as `resolve_federation`.  Passing a name that was
//!         never registered (or was subsequently unregistered) must return
//!         `StreamError::StreamNotFound` — the identical error that
//!         `resolve_federation` returns for the same name.

#![cfg(test)]

extern crate std;

use crate::types::CreateStreamParams;
use crate::{SoroStreamContract, SoroStreamContractClient, StreamError};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env, String,
};

// ── shared helpers ────────────────────────────────────────────────────────────

struct Fixture {
    env: Env,
    contract: Address,
    token: Address,
    admin: Address,
    sender: Address,
    recipient: Address,
}

fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();
    env.cost_estimate().budget().reset_unlimited();
    env.ledger().set_timestamp(1_000_000);

    let contract = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();

    let admin = Address::generate(&env);
    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);

    StellarAssetClient::new(&env, &token).mint(&sender, &500_000_000);

    let c = SoroStreamContractClient::new(&env, &contract);
    c.initialize(&admin, &String::from_str(&env, "1.0.0"));
    c.add_token_to_whitelist(&admin, &token);
    c.set_min_duration(&admin, &0u64);

    Fixture { env, contract, token, admin, sender, recipient }
}

fn client(f: &Fixture) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&f.env, &f.contract)
}

fn params(nonce: u64) -> CreateStreamParams {
    CreateStreamParams {
        cliff_seconds: 0,
        nonce,
        renew_count: None,
        recurrence: None,
        lock_until: 0,
        allow_recipient_termination: false,
        non_transferable: false,
        holdback_amount: 0,
        withdrawal_steps: None,
        min_withdrawal_amount: None,
        sponsor: None,
        requires_recipient_approval: false,
        priority: None,
        tags: None,
        metadata_uri: None,
    }
}

/// Create a minimal 10-second stream and advance past its end so it is prunable.
fn make_expired_stream(f: &Fixture, nonce: u64) -> u64 {
    let c = client(f);
    let stream_id = c.create_stream(
        &f.sender,
        &f.recipient,
        &f.token,
        &1_000,
        &10,
        &false,
        &params(nonce),
    );
    // Advance time well past end_time.
    f.env.ledger().set_timestamp(1_000_000 + 10 + 1);
    stream_id
}

// ═══════════════════════════════════════════════════════════════════════════════
// Issue #1152 — prune_expired_streams reads live admin, not a stale cached one
// ═══════════════════════════════════════════════════════════════════════════════

/// After `set_admin`, the **new** admin can immediately call
/// `prune_expired_streams`.  The old admin must be rejected.
#[test]
fn test_1152_new_admin_can_prune_after_set_admin() {
    let f = setup();
    let c = client(&f);

    let stream_id = make_expired_stream(&f, 0);

    let new_admin = Address::generate(&f.env);
    c.set_admin(&new_admin);

    // New admin works.
    let pruned = c.prune_expired_streams(&new_admin, &soroban_sdk::vec![&f.env, stream_id]);
    assert_eq!(pruned, 1, "new admin should prune the expired stream");
}

/// The old admin is rejected after `set_admin` replaces it.  The contract
/// must not hold onto a stale reference.
#[test]
fn test_1152_old_admin_rejected_after_set_admin() {
    let f = setup();
    let c = client(&f);

    let stream_id = make_expired_stream(&f, 1);

    let new_admin = Address::generate(&f.env);
    c.set_admin(&new_admin);

    // Old admin must be rejected.
    let result = c.try_prune_expired_streams(
        &f.admin,
        &soroban_sdk::vec![&f.env, stream_id],
    );
    assert!(
        result.is_err(),
        "old admin must be rejected after set_admin"
    );
}

/// Calling `set_admin` twice in a row: only the second new admin can prune.
#[test]
fn test_1152_double_set_admin_only_latest_admin_succeeds() {
    let f = setup();
    let c = client(&f);

    let stream_id = make_expired_stream(&f, 2);

    let admin_b = Address::generate(&f.env);
    let admin_c = Address::generate(&f.env);
    c.set_admin(&admin_b);
    c.set_admin(&admin_c);

    // admin_b is now also stale.
    let result_b = c.try_prune_expired_streams(
        &admin_b,
        &soroban_sdk::vec![&f.env, stream_id],
    );
    assert!(result_b.is_err(), "intermediate admin must also be rejected");

    // admin_c is the live admin.
    let pruned = c.prune_expired_streams(&admin_c, &soroban_sdk::vec![&f.env, stream_id]);
    assert_eq!(pruned, 1);
}

// ═══════════════════════════════════════════════════════════════════════════════
// Issue #1153 — prune_expired_streams silently skips nonexistent stream IDs
// ═══════════════════════════════════════════════════════════════════════════════

/// A Vec containing only IDs that were never stored returns `pruned_count == 0`.
#[test]
fn test_1153_nonexistent_ids_return_zero_pruned_count() {
    let f = setup();
    let c = client(&f);

    let phantom_ids = soroban_sdk::vec![&f.env, 999_999u64, 888_888u64, 777_777u64];
    let pruned = c.prune_expired_streams(&f.admin, &phantom_ids);
    assert_eq!(pruned, 0, "nonexistent IDs must not contribute to pruned_count");
}

/// A mix of a valid expired stream and several nonexistent IDs: only the real
/// stream increments the count.
#[test]
fn test_1153_mixed_real_and_phantom_ids_count_only_real() {
    let f = setup();
    let c = client(&f);

    let stream_id = make_expired_stream(&f, 3);
    let ids = soroban_sdk::vec![&f.env, 999_999u64, stream_id, 888_888u64];

    let pruned = c.prune_expired_streams(&f.admin, &ids);
    assert_eq!(pruned, 1, "only the real expired stream should be counted");
}

/// An entirely empty Vec is handled without error and returns zero.
#[test]
fn test_1153_empty_vec_returns_zero_without_error() {
    let f = setup();
    let c = client(&f);

    let pruned = c.prune_expired_streams(&f.admin, &soroban_sdk::vec![&f.env]);
    assert_eq!(pruned, 0);
}

/// A live (non-expired) stream mixed with nonexistent IDs: neither contributes
/// to the count because the live stream's end_time has not been reached.
#[test]
fn test_1153_active_stream_plus_phantom_still_zero() {
    let f = setup();
    let c = client(&f);

    // Create a stream but do NOT advance time — it is still active.
    let stream_id = client(&f).create_stream(
        &f.sender,
        &f.recipient,
        &f.token,
        &1_000,
        &3_600, // 1-hour stream
        &false,
        &params(4),
    );

    let ids = soroban_sdk::vec![&f.env, stream_id, 999_000u64];
    let pruned = c.prune_expired_streams(&f.admin, &ids);
    assert_eq!(pruned, 0, "active stream and phantom ID must both be skipped");
}

// ═══════════════════════════════════════════════════════════════════════════════
// Issue #1154 — get_stream_with_rate_limit read limiter is independent from
//               the stream-creation rate limit (remaining_quota)
// ═══════════════════════════════════════════════════════════════════════════════

/// Exhausting the read rate limit (10 calls/ledger per caller) must leave
/// the creation quota of that same caller completely untouched.
#[test]
fn test_1154_read_limit_exhaustion_does_not_affect_creation_quota() {
    let f = setup();
    let c = client(&f);

    // Create one stream so there is something to read.
    let stream_id = c.create_stream(
        &f.sender,
        &f.recipient,
        &f.token,
        &10_000,
        &3_600,
        &false,
        &params(0),
    );

    // Set up a tight creation rate limit: window = 10 ledgers, max = 3 creations.
    c.set_rate_limit_window(&f.admin, &10u32);
    c.set_rate_limit_max(&f.admin, &3u32);

    let caller = Address::generate(&f.env);

    // Record the creation quota before exhausting the read limiter.
    let quota_before = c.remaining_quota(&caller);

    // Exhaust the read rate limit (10 calls per ledger by default).
    // Calls 1-10 succeed; call 11 must fail with RateLimitExceeded.
    for _ in 0..10 {
        c.get_stream_with_rate_limit(&caller, &stream_id);
    }
    let read_result = c.try_get_stream_with_rate_limit(&caller, &stream_id);
    assert_eq!(
        read_result.unwrap_err().unwrap(),
        StreamError::RateLimitExceeded,
        "11th read in the same ledger must be rejected"
    );

    // Creation quota must be unchanged.
    let quota_after = c.remaining_quota(&caller);
    assert_eq!(
        quota_before, quota_after,
        "creation quota must not be affected by read rate limit exhaustion"
    );
}

/// Exhausting the creation rate limit must not affect the read rate limit.
#[test]
fn test_1154_creation_limit_exhaustion_does_not_affect_read_limit() {
    let f = setup();
    let c = client(&f);

    // Create a stream up-front while there is no cap active yet, so we have
    // something to read later.
    let stream_id = c.create_stream(
        &f.sender, &f.recipient, &f.token, &10_000, &3_600, &false, &params(30),
    );

    // Set a creation cap of 2 per 100-ledger window for a fresh address.
    c.set_rate_limit_window(&f.admin, &100u32);
    c.set_rate_limit_max(&f.admin, &2u32);

    let creator = Address::generate(&f.env);
    StellarAssetClient::new(&f.env, &f.token).mint(&creator, &500_000_000);

    // Consume both creation slots for `creator`.
    c.create_stream(&creator, &f.recipient, &f.token, &1_000, &3_600, &false, &params(31));
    c.create_stream(&creator, &f.recipient, &f.token, &1_000, &3_600, &false, &params(32));

    // A third creation attempt by `creator` must fail.
    let create_result = c.try_create_stream(
        &creator, &f.recipient, &f.token, &1_000, &3_600, &false, &params(33),
    );
    assert!(create_result.is_err(), "third creation must be rejected");

    // `creator`'s creation quota is now 0, but the read rate limiter for
    // `creator` has an independent budget and must still allow reads.
    let stream = c.get_stream_with_rate_limit(&creator, &stream_id);
    assert_eq!(
        stream.id, stream_id,
        "read must succeed even when creation quota is exhausted"
    );
}

/// Two different callers each have an independent read budget.
/// Caller A exhausting its read limit must not affect Caller B.
#[test]
fn test_1154_read_limit_is_per_caller() {
    let f = setup();
    let c = client(&f);

    let stream_id = c.create_stream(
        &f.sender,
        &f.recipient,
        &f.token,
        &10_000,
        &7_200,
        &false,
        &params(20),
    );

    let caller_a = Address::generate(&f.env);
    let caller_b = Address::generate(&f.env);

    // Exhaust caller_a's read budget.
    for _ in 0..10 {
        c.get_stream_with_rate_limit(&caller_a, &stream_id);
    }
    // caller_a is now rate-limited.
    let a_result = c.try_get_stream_with_rate_limit(&caller_a, &stream_id);
    assert_eq!(a_result.unwrap_err().unwrap(), StreamError::RateLimitExceeded);

    // caller_b's budget is unaffected.
    let b_stream = c.get_stream_with_rate_limit(&caller_b, &stream_id);
    assert_eq!(b_stream.id, stream_id, "caller_b must still be able to read");
}

// ═══════════════════════════════════════════════════════════════════════════════
// Issue #1155 — create_stream_with_federation rejects unregistered names with
//               the same error that resolve_federation returns
// ═══════════════════════════════════════════════════════════════════════════════

/// A federation_name that was never registered must cause
/// `create_stream_with_federation` to return `StreamNotFound`, matching
/// the error that `resolve_federation` returns for the same name.
#[test]
fn test_1155_unregistered_federation_name_returns_stream_not_found() {
    let f = setup();
    let c = client(&f);

    let unknown = String::from_str(&f.env, "alice*example.org");

    // resolve_federation returns StreamNotFound for the unregistered name.
    let resolve_err = c
        .try_resolve_federation(&unknown)
        .unwrap_err()
        .unwrap();
    assert_eq!(
        resolve_err,
        StreamError::StreamNotFound,
        "resolve_federation must return StreamNotFound for unknown name"
    );

    // create_stream_with_federation must surface the identical error.
    let create_err = c
        .try_create_stream_with_federation(
            &f.sender,
            &unknown,
            &f.token,
            &10_000,
            &3_600,
            &0u64,
            &0u64,
            &false,
            &None::<u32>,
            &0u64,
            &false,
            &false,
        )
        .unwrap_err()
        .unwrap();
    assert_eq!(
        create_err, resolve_err,
        "create_stream_with_federation must return the same error as resolve_federation"
    );
}

/// A name that was registered and then unregistered is treated as unknown:
/// both `resolve_federation` and `create_stream_with_federation` must return
/// `StreamNotFound`.
#[test]
fn test_1155_unregistered_after_register_returns_stream_not_found() {
    let f = setup();
    let c = client(&f);

    let name = String::from_str(&f.env, "bob*example.org");
    let target = Address::generate(&f.env);

    // Register then immediately unregister.
    c.register_federation(&f.admin, &name, &target);
    c.unregister_federation(&f.admin, &name);

    // Both entry points must now return StreamNotFound.
    let resolve_err = c.try_resolve_federation(&name).unwrap_err().unwrap();
    assert_eq!(resolve_err, StreamError::StreamNotFound);

    let create_err = c
        .try_create_stream_with_federation(
            &f.sender,
            &name,
            &f.token,
            &10_000,
            &3_600,
            &0u64,
            &0u64,
            &false,
            &None::<u32>,
            &0u64,
            &false,
            &false,
        )
        .unwrap_err()
        .unwrap();
    assert_eq!(create_err, StreamError::StreamNotFound);
}

/// Happy path: a registered name resolves correctly and
/// `create_stream_with_federation` succeeds.
#[test]
fn test_1155_registered_name_allows_create() {
    let f = setup();
    let c = client(&f);

    let name = String::from_str(&f.env, "carol*example.org");
    c.register_federation(&f.admin, &name, &f.recipient);

    // resolve_federation must return the registered address.
    let resolved = c.resolve_federation(&name);
    assert_eq!(resolved, f.recipient);

    // create_stream_with_federation must succeed.
    let stream_id = c.create_stream_with_federation(
        &f.sender,
        &name,
        &f.token,
        &10_000,
        &3_600,
        &0u64,
        &0u64,
        &false,
        &None::<u32>,
        &0u64,
        &false,
        &false,
    );
    assert!(stream_id > 0, "create must return a valid stream ID");
}

/// An empty federation name is never registered, so both `resolve_federation`
/// and `create_stream_with_federation` must return `StreamNotFound` — the same
/// error, confirming the two code-paths share the registry lookup for all names
/// including degenerate ones.
#[test]
fn test_1155_empty_name_returns_stream_not_found() {
    let f = setup();
    let c = client(&f);

    let empty = String::from_str(&f.env, "");

    // resolve_federation must return StreamNotFound for the empty name.
    let resolve_err = c.try_resolve_federation(&empty).unwrap_err().unwrap();
    assert_eq!(
        resolve_err,
        StreamError::StreamNotFound,
        "resolve_federation must return StreamNotFound for empty name"
    );

    // create_stream_with_federation must return the identical error.
    let create_err = c
        .try_create_stream_with_federation(
            &f.sender,
            &empty,
            &f.token,
            &10_000,
            &3_600,
            &0u64,
            &0u64,
            &false,
            &None::<u32>,
            &0u64,
            &false,
            &false,
        )
        .unwrap_err()
        .unwrap();
    assert_eq!(
        create_err, resolve_err,
        "create_stream_with_federation must return the same error as resolve_federation for empty name"
    );
}
