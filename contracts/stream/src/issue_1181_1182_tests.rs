// Issues #1181 and #1182 — metadata expiry semantics and milestone event
// naming.
//
// #1181: `get_metadata` reads a *temporary*-storage blob that must disappear
//        after its documented ~24-hour window, while `get_metadata_uri` reads
//        a durable field of the persistent stream record that must not. The
//        two channels are independent; this pins that difference.
// #1182: `release_milestone` and `approve_milestone` both leave a milestone in
//        the `Released` state, so an off-chain indexer can only tell the two
//        transitions apart by the event name. Each must emit its own,
//        distinctly-named event and never the other's.
#![cfg(test)]

extern crate std;

use crate::types::MilestoneStatus;
use crate::{CreateStreamParams, SoroStreamContract, SoroStreamContractClient};
use soroban_sdk::{
    testutils::{Address as _, Events, Ledger},
    token::{Client as TokenClient, StellarAssetClient},
    Address, Bytes, BytesN, Env, IntoVal, Symbol, Val,
};

struct Fixture {
    env: Env,
    contract: Address,
    token: Address,
    sender: Address,
    recipient: Address,
}

fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();
    env.cost_estimate().budget().reset_unlimited();

    let contract = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();

    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);

    let client = SoroStreamContractClient::new(&env, &contract);
    client.initialize(&sender, &soroban_sdk::String::from_str(&env, "1.0.0"));
    client.add_token_to_whitelist(&sender, &token);
    client.set_min_duration(&sender, &0u64);

    Fixture {
        env,
        contract,
        token,
        sender,
        recipient,
    }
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

fn client(f: &Fixture) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&f.env, &f.contract)
}

fn mint(f: &Fixture, to: &Address, amount: &i128) {
    StellarAssetClient::new(&f.env, &f.token).mint(to, amount);
}

/// Returns every published event whose first topic is the symbol `name`.
fn find_events(
    env: &Env,
    all: &soroban_sdk::Vec<(Address, soroban_sdk::Vec<Val>, Val)>,
    name: &str,
) -> std::vec::Vec<(Address, soroban_sdk::Vec<Val>, Val)> {
    all.iter()
        .filter(|(_, topics, _)| {
            if topics.is_empty() {
                return false;
            }
            let first: Symbol = topics.get(0).unwrap().into_val(env);
            first == Symbol::new(env, name)
        })
        .collect()
}

/// Number of currently visible events named `name`.
///
/// Counting before and after a call makes the assertion independent of whether
/// the host keeps or clears the event buffer between invocations: only the
/// *delta* is attributed to the call under test.
fn event_count(env: &Env, name: &str) -> usize {
    find_events(env, &env.events().all(), name).len()
}

// ── Issue #1181 ──────────────────────────────────────────────────────────────

/// The temporary metadata blob self-expires after its ~24-hour window while
/// the durable metadata URI does not.
///
/// The window is ledger-based (17 280 ledgers ≈ 24 h at 5 s/ledger), so the
/// test advances the sequence number one ledger past the blob's TTL. The
/// stream record itself is kept alive with `bump_stream_ttl` — the point is
/// that the blob expires *on its own*, not because the whole stream went away.
#[test]
fn metadata_blob_expires_after_24_hours_while_metadata_uri_persists() {
    let f = setup();
    let c = client(&f);
    f.env.ledger().set_timestamp(0);
    mint(&f, &f.sender, &1_000_000);

    // Long-lived stream so its persistent record outlives the blob's window.
    let stream_id = c.create_stream(
        &f.sender,
        &f.recipient,
        &f.token,
        &1_000_000,
        &1_000_000,
        &false,
        &params(0),
    );

    let uri = soroban_sdk::String::from_str(&f.env, "https://cdn.example.com/stream/0001.json");
    c.update_metadata_uri(&f.sender, &stream_id, &Some(uri.clone()));

    let blob = Bytes::from_slice(&f.env, b"invoice-2026-12-20");
    c.update_metadata(&f.sender, &stream_id, &blob);

    assert_eq!(c.get_metadata(&stream_id), Some(blob.clone()));
    assert_eq!(c.get_metadata_uri(&stream_id), Some(uri.clone()));

    // Keep the persistent stream record alive across the window (what an
    // indexer does with bump_stream_ttl). The blob's *temporary* entry must
    // still vanish by itself.
    c.bump_stream_ttl(&stream_id);

    // 17 280 ledgers ≈ 24 h at 5 s/ledger: one ledger past the blob's TTL.
    let seq = f.env.ledger().sequence();
    f.env.ledger().set_sequence_number(seq + 17_281);

    assert_eq!(
        c.get_metadata(&stream_id),
        None,
        "the temporary blob must report None once its ~24h window has elapsed (#1181)"
    );
    assert_eq!(
        c.get_metadata_uri(&stream_id),
        Some(uri),
        "the durable URI must outlive the blob: the two metadata channels are independent"
    );

    // Re-attaching starts a fresh window; it does not resurrect the old blob.
    let fresh = Bytes::from_slice(&f.env, b"invoice-2026-12-21");
    c.update_metadata(&f.sender, &stream_id, &fresh);
    assert_eq!(c.get_metadata(&stream_id), Some(fresh));
}

// ── Issue #1182 ──────────────────────────────────────────────────────────────

/// `release_milestone` and `approve_milestone` emit differently-named events.
///
/// Both transitions write the same `MilestoneStatus::Released` state, so the
/// event name is the only signal an indexer has for "released by the sender"
/// versus "approved by the configured approver". Each call must therefore emit
/// exactly its own event and never the other one's.
#[test]
fn release_and_approve_milestones_emit_distinctly_named_events() {
    let f = setup();
    let c = client(&f);
    f.env.ledger().set_timestamp(0);
    mint(&f, &f.sender, &20_000);

    // Stream A: sender-gated (no approver) — the `release_milestone` path.
    let mut release_milestones = soroban_sdk::Vec::new(&f.env);
    release_milestones.push_back((6_000i128, 1_000u64, BytesN::from_array(&f.env, &[1u8; 32])));
    release_milestones.push_back((4_000i128, 2_000u64, BytesN::from_array(&f.env, &[2u8; 32])));
    let released_id = c.create_stream_with_milestones(
        &f.sender,
        &f.recipient,
        &f.token,
        &10_000,
        &release_milestones,
        &1u64,
        &0u64,
        &false,
    );

    // Stream B: approver-gated — the `approve_milestone` path.
    let approver = Address::generate(&f.env);
    let mut approve_milestones = soroban_sdk::Vec::new(&f.env);
    approve_milestones.push_back((6_000i128, BytesN::from_array(&f.env, &[3u8; 32])));
    approve_milestones.push_back((4_000i128, BytesN::from_array(&f.env, &[4u8; 32])));
    let approved_id = c.create_stream_with_approval(
        &f.sender,
        &f.recipient,
        &f.token,
        &10_000,
        &approve_milestones,
        &2u64,
        &0u64,
        &false,
        &approver,
    );

    // ── release_milestone emits MilestoneReleased, never MilestoneApproved ──
    let released_before = event_count(&f.env, "MilestoneReleased");
    let approved_before = event_count(&f.env, "MilestoneApproved");

    c.release_milestone(&released_id, &0u32, &f.sender);

    assert_eq!(
        event_count(&f.env, "MilestoneReleased"),
        released_before + 1,
        "release_milestone must emit MilestoneReleased (#1182)"
    );
    assert_eq!(
        event_count(&f.env, "MilestoneApproved"),
        approved_before,
        "release_milestone must not emit the approve-path event name"
    );

    let release_events = find_events(&f.env, &f.env.events().all(), "MilestoneReleased");
    let (emitter, topics, data) = release_events.last().expect("MilestoneReleased emitted");
    assert_eq!(*emitter, f.contract, "emitter must be the stream contract");
    assert_eq!(topics.len(), 2, "topics must be (name, stream_id)");
    let release_topic_id: u64 = topics.get(1).unwrap().into_val(&f.env);
    assert_eq!(release_topic_id, released_id, "topics[1] must be the released stream id");
    let (release_index, release_nonce): (u32, u64) = data.clone().into_val(&f.env);
    assert_eq!(release_index, 0, "data[0] must be the released milestone index");
    assert!(release_nonce > 0, "data[1] must be the per-stream event nonce");

    // ── approve_milestone emits MilestoneApproved, never MilestoneReleased ──
    let released_before = event_count(&f.env, "MilestoneReleased");
    let approved_before = event_count(&f.env, "MilestoneApproved");

    c.approve_milestone(&approved_id, &0u32, &approver);

    assert_eq!(
        event_count(&f.env, "MilestoneApproved"),
        approved_before + 1,
        "approve_milestone must emit MilestoneApproved (#1182)"
    );
    assert_eq!(
        event_count(&f.env, "MilestoneReleased"),
        released_before,
        "approve_milestone must not emit the release-path event name"
    );

    let approve_events = find_events(&f.env, &f.env.events().all(), "MilestoneApproved");
    let (emitter, topics, data) = approve_events.last().expect("MilestoneApproved emitted");
    assert_eq!(*emitter, f.contract, "emitter must be the stream contract");
    assert_eq!(topics.len(), 2, "topics must be (name, stream_id)");
    let approve_topic_id: u64 = topics.get(1).unwrap().into_val(&f.env);
    assert_eq!(approve_topic_id, approved_id, "topics[1] must be the approved stream id");
    let (approve_index, recorded_approver): (u32, Address) = data.clone().into_val(&f.env);
    assert_eq!(approve_index, 0, "data[0] must be the approved milestone index");
    assert_eq!(recorded_approver, approver, "data[1] must be the approver address");

    // Both paths reach the same terminal state — the event name really is the
    // only distinction an off-chain consumer gets.
    let released_stream = c.get_stream(&released_id);
    let approved_stream = c.get_stream(&approved_id);
    assert_eq!(
        released_stream.options.milestones.get(0).unwrap().status,
        MilestoneStatus::Released
    );
    assert_eq!(
        approved_stream.options.milestones.get(0).unwrap().status,
        MilestoneStatus::Released
    );
    assert_ne!(
        Symbol::new(&f.env, "MilestoneReleased"),
        Symbol::new(&f.env, "MilestoneApproved"),
        "the two event names must be distinct so indexers can split the paths"
    );
}
