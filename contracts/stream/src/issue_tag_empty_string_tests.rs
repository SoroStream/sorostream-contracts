//! Issue — get_streams_by_tag with empty String must not match None-cleared streams
//!
//! `set_stream_tag` takes `Option<String>` and `None` clears a tag by removing
//! the storage entry and unindexing the stream from the tag index.
//! `get_streams_by_tag` takes a plain `String` (never `Option`).
//!
//! The concern: if the two representations collide internally — e.g. if an
//! empty `String("")` resolves to the same storage key as a missing/None tag —
//! then querying with `""` could accidentally surface streams whose tag was
//! cleared.
//!
//! This module confirms they are distinct:
//!   1. A stream whose tag is cleared to `None` does NOT appear in results
//!      for `get_streams_by_tag(sender, "")`.
//!   2. A stream explicitly tagged `""` (empty string) is indexed and found
//!      by `get_streams_by_tag(sender, "")`, but only before the tag is cleared.
//!   3. After clearing a tag, `get_streams_by_tag(sender, original_tag)` also
//!      returns empty.
//!   4. A stream with no tag ever set is likewise absent from `""` results.

#[cfg(test)]
use super::*;
#[cfg(test)]
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    Address, Env, String,
};

// ── helpers ───────────────────────────────────────────────────────────────────

#[cfg(test)]
struct TestEnv {
    env: Env,
    contract_id: Address,
    token_id: Address,
    admin: Address,
    sender: Address,
    recipient: Address,
}

#[cfg(test)]
fn setup() -> TestEnv {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();
    env.ledger().set_timestamp(0);

    let contract_id = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token_id = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();

    let admin = Address::generate(&env);
    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);

    StellarAssetClient::new(&env, &token_id).mint(&sender, &10_000_000);

    let c = SoroStreamContractClient::new(&env, &contract_id);
    c.initialize(&admin, &String::from_str(&env, "1.0.0"));
    c.add_token_to_whitelist(&admin, &token_id);
    c.set_min_duration(&admin, &0u64);

    TestEnv { env, contract_id, token_id, admin, sender, recipient }
}

#[cfg(test)]
fn client(t: &TestEnv) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&t.env, &t.contract_id)
}

/// Minimal stream params with a unique nonce.
#[cfg(test)]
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

// ── Tests ─────────────────────────────────────────────────────────────────────

/// A stream whose tag was cleared to `None` via `set_stream_tag(tag: None)`
/// must NOT appear when querying with an empty-string tag `""`.
///
/// This guards against the two representations colliding: `None` (removed
/// storage entry) must map to a different key than `String("")`.
#[test]
#[cfg(test)]
fn test_cleared_tag_none_does_not_match_empty_string_query() {
    let t = setup();
    let c = client(&t);

    // Create a stream and assign a real tag.
    let stream_id = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(0),
    );
    c.set_stream_tag(
        &stream_id,
        &t.sender,
        &Some(String::from_str(&t.env, "payroll")),
    );

    // Confirm the stream appears under its tag.
    let found_before = c.get_streams_by_tag(
        &t.sender,
        &String::from_str(&t.env, "payroll"),
        &0, &20,
    );
    assert_eq!(found_before.len(), 1, "stream must appear under its tag before clearing");

    // Clear the tag (set to None).
    c.set_stream_tag(&stream_id, &t.sender, &None);

    // Querying the original tag should now return nothing.
    let found_original = c.get_streams_by_tag(
        &t.sender,
        &String::from_str(&t.env, "payroll"),
        &0, &20,
    );
    assert_eq!(
        found_original.len(), 0,
        "stream must no longer appear under original tag after clearing"
    );

    // Querying with empty string must also return nothing — the cleared stream
    // was indexed under "payroll", not under "", and its removal via None must
    // not accidentally index it under "".
    let found_empty = c.get_streams_by_tag(
        &t.sender,
        &String::from_str(&t.env, ""),
        &0, &20,
    );
    assert_eq!(
        found_empty.len(), 0,
        "stream cleared to None must not appear in results for empty-string tag query"
    );
}

/// A stream that was never tagged must not appear in `get_streams_by_tag` with
/// any tag, including the empty string.
#[test]
#[cfg(test)]
fn test_untagged_stream_absent_from_empty_string_query() {
    let t = setup();
    let c = client(&t);

    // Create a stream and never set a tag.
    let _stream_id = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(1),
    );

    let found = c.get_streams_by_tag(
        &t.sender,
        &String::from_str(&t.env, ""),
        &0, &20,
    );
    assert_eq!(
        found.len(), 0,
        "a stream with no tag ever set must not appear for an empty-string query"
    );
}

/// A stream explicitly tagged with the empty string `""` IS indexed under that
/// key and IS returned by `get_streams_by_tag(sender, "")`.
/// After its tag is cleared to `None`, it is no longer returned.
#[test]
#[cfg(test)]
fn test_explicit_empty_string_tag_is_indexed_then_cleared() {
    let t = setup();
    let c = client(&t);

    let stream_id = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(2),
    );

    // Explicitly set tag to "".
    c.set_stream_tag(
        &stream_id,
        &t.sender,
        &Some(String::from_str(&t.env, "")),
    );

    // The stream must appear when queried with "".
    let found_after_set = c.get_streams_by_tag(
        &t.sender,
        &String::from_str(&t.env, ""),
        &0, &20,
    );
    assert_eq!(
        found_after_set.len(), 1,
        "stream with explicit empty-string tag must be returned by empty-string query"
    );

    // Clear the tag.
    c.set_stream_tag(&stream_id, &t.sender, &None);

    // Now the stream must NOT appear for the empty-string query.
    let found_after_clear = c.get_streams_by_tag(
        &t.sender,
        &String::from_str(&t.env, ""),
        &0, &20,
    );
    assert_eq!(
        found_after_clear.len(), 0,
        "stream cleared from explicit empty-string tag must disappear from empty-string query"
    );
}

/// Multiple streams: one with a real tag, one cleared to None, one untagged.
/// Only the stream with the real tag should appear for that tag query; none
/// should appear for the empty-string query.
#[test]
#[cfg(test)]
fn test_mixed_tag_states_empty_string_query_returns_nothing() {
    let t = setup();
    let c = client(&t);

    // Stream A: tagged "vesting".
    let stream_a = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(3),
    );
    c.set_stream_tag(
        &stream_a,
        &t.sender,
        &Some(String::from_str(&t.env, "vesting")),
    );

    // Stream B: tagged then cleared to None.
    let stream_b = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(4),
    );
    c.set_stream_tag(
        &stream_b,
        &t.sender,
        &Some(String::from_str(&t.env, "subscription")),
    );
    c.set_stream_tag(&stream_b, &t.sender, &None);

    // Stream C: never tagged.
    let _stream_c = c.create_stream(
        &t.sender, &t.recipient, &t.token_id,
        &1_000, &1_000, &false,
        &params(5),
    );

    // "vesting" query returns only stream A.
    let vesting_results = c.get_streams_by_tag(
        &t.sender,
        &String::from_str(&t.env, "vesting"),
        &0, &20,
    );
    assert_eq!(vesting_results.len(), 1);
    assert_eq!(vesting_results.get(0).unwrap().id, stream_a);

    // "subscription" query returns nothing (stream B was cleared).
    let sub_results = c.get_streams_by_tag(
        &t.sender,
        &String::from_str(&t.env, "subscription"),
        &0, &20,
    );
    assert_eq!(sub_results.len(), 0, "cleared stream must not appear under old tag");

    // Empty-string query returns nothing — no stream is indexed under "".
    let empty_results = c.get_streams_by_tag(
        &t.sender,
        &String::from_str(&t.env, ""),
        &0, &20,
    );
    assert_eq!(
        empty_results.len(), 0,
        "empty-string query must return 0: None-cleared and untagged streams are distinct from \"\""
    );
}

