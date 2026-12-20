// Issues #1174, #1175, #1176, #1178 — interface semantics for
// `clone_stream` overrides, `partial_cancel_stream`'s return value,
// `top_up`'s token parameter, and `get_claimable` vs `get_accrued_balance`.
//
// Each test pins one documented behaviour of an entry point declared in
// `contracts/stream/src/interface.rs`, so the docs and the implementation
// cannot drift apart silently.
#![cfg(test)]

extern crate std;

use crate::errors::StreamError;
use crate::types::StreamStatus;
use crate::{CreateStreamParams, SoroStreamContract, SoroStreamContractClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::{Client as TokenClient, StellarAssetClient},
    Address, Env,
};

/// Two whitelisted tokens so `top_up` can be offered the wrong one.
struct Fixture {
    env: Env,
    contract: Address,
    token: Address,
    other_token: Address,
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
    let other_token_admin = Address::generate(&env);
    let other_token = env
        .register_stellar_asset_contract_v2(other_token_admin)
        .address();

    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);

    let client = SoroStreamContractClient::new(&env, &contract);
    client.initialize(&sender, &soroban_sdk::String::from_str(&env, "1.0.0"));
    client.add_token_to_whitelist(&sender, &token);
    client.add_token_to_whitelist(&sender, &other_token);
    client.set_min_duration(&sender, &0u64);

    Fixture {
        env,
        contract,
        token,
        other_token,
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

fn mint(f: &Fixture, token: &Address, to: &Address, amount: &i128) {
    StellarAssetClient::new(&f.env, token).mint(to, amount);
}

fn balance(f: &Fixture, token: &Address, who: &Address) -> i128 {
    TokenClient::new(&f.env, token).balance(who)
}

// ── Issue #1178 ─────────────────────────────────────────────────────────────

/// `get_claimable` is net-of-claims (measured from `last_withdraw_time`);
/// `get_accrued_balance` is gross accrual (measured from `start_time`).
///
/// They agree at the same instant until the first withdrawal, then diverge by
/// exactly the amount already claimed.
#[test]
fn accrued_balance_is_gross_while_claimable_is_net_of_withdrawals() {
    let f = setup();
    let c = client(&f);
    f.env.ledger().set_timestamp(0);
    mint(&f, &f.token, &f.sender, &1_000_000);

    // 1_000_000 stroops over 1000s → flow rate 1000/s, cliff at start (0).
    let id = c.create_stream(
        &f.sender,
        &f.recipient,
        &f.token,
        &1_000_000,
        &1000,
        &false,
        &params(0),
    );

    // ── Point 1: t = 300, before any claim ──────────────────────────────────
    // Nothing has been withdrawn yet, so the two reads agree exactly: they are
    // not redundant aliases, they are two spellings of the same number that
    // only part ways once a withdrawal happens.
    f.env.ledger().set_timestamp(300);
    assert_eq!(c.get_accrued_balance(&id, &f.recipient), 300_000);
    assert_eq!(c.get_claimable(&id), 300_000);

    c.withdraw(&id, &f.recipient);
    assert_eq!(balance(&f, &f.token, &f.recipient), 300_000);

    // ── Point 2: same instant, immediately after the claim ──────────────────
    // Claimable collapses to 0 (net), accrual still reports the full gross.
    f.env.ledger().set_timestamp(300);
    assert_eq!(c.get_claimable(&id), 0);
    assert_eq!(c.get_accrued_balance(&id, &f.recipient), 300_000);

    // ── Point 3: t = 500 ────────────────────────────────────────────────────
    // Claimable regrows from `last_withdraw_time` (300 → 200_000);
    // accrual keeps counting from `start_time` (0 → 500_000).
    f.env.ledger().set_timestamp(500);
    assert_eq!(c.get_claimable(&id), 200_000);
    assert_eq!(c.get_accrued_balance(&id, &f.recipient), 500_000);

    // The gap between them is precisely the already-withdrawn amount:
    // net + claimed == gross (the escrow cap has not bound yet).
    assert_eq!(
        c.get_accrued_balance(&id, &f.recipient) - c.get_claimable(&id),
        300_000
    );
    assert_eq!(c.get_stream(&id).options.total_withdrawn, 300_000);

    // The recipient's actual token balance matches the *net* read, not the
    // gross one: 300_000 already paid + 200_000 claimable == 500_000 accrued.
    assert_eq!(
        balance(&f, &f.token, &f.recipient) + c.get_claimable(&id),
        c.get_accrued_balance(&id, &f.recipient)
    );
}

// ── Issue #1175 ─────────────────────────────────────────────────────────────

/// `partial_cancel_stream` returns the stream id of the newly created
/// continuation stream — *not* a refunded token amount. The refund itself is
/// observed as an `i128` token transfer.
#[test]
fn partial_cancel_returns_continuation_stream_id_not_refund_amount() {
    let f = setup();
    let c = client(&f);
    f.env.ledger().set_timestamp(0);
    mint(&f, &f.token, &f.sender, &1_000_000);

    let id = c.create_stream(
        &f.sender,
        &f.recipient,
        &f.token,
        &1_000_000,
        &1000,
        &false,
        &params(0),
    );

    f.env.ledger().set_timestamp(200);
    let returned = c.partial_cancel_stream(&id, &f.sender, &300_000);

    // The returned u64 is a *stream id*: it addresses a live continuation
    // stream and differs from the cancelled original.
    assert_ne!(returned, id);
    let continuation = c.get_stream(&returned);
    assert_eq!(continuation.status, StreamStatus::Active);
    // 1_000_000 deposit − 200_000 earned by t=200 − 300_000 refunded.
    assert_eq!(continuation.deposit, 500_000);
    assert_eq!(continuation.flow_rate, 1000);
    assert_eq!(continuation.start_time, 200);
    // 500_000 / 1000 → 500s of remaining duration.
    assert_eq!(continuation.end_time, 700);

    // The original stream is permanently cancelled.
    assert_eq!(c.get_stream(&id).status, StreamStatus::Cancelled);

    // The *refund* never appears in the return value — it shows up as a token
    // transfer: 300_000 back to the sender, 200_000 earned to the recipient.
    assert_eq!(balance(&f, &f.token, &f.sender), 300_000);
    assert_eq!(balance(&f, &f.token, &f.recipient), 200_000);

    // The continuation stream is independently claimable from its own id.
    f.env.ledger().set_timestamp(400);
    assert_eq!(c.get_claimable(&returned), 200_000);
    c.withdraw(&returned, &f.recipient);
    assert_eq!(balance(&f, &f.token, &f.recipient), 400_000);
}

// ── Issue #1176 ─────────────────────────────────────────────────────────────

/// `top_up` must reject a token that differs from the stream's stored token,
/// before any state or balance changes.
#[test]
fn top_up_rejects_a_token_that_differs_from_the_streams_token() {
    let f = setup();
    let c = client(&f);
    f.env.ledger().set_timestamp(0);
    mint(&f, &f.token, &f.sender, &1_000_000);
    mint(&f, &f.other_token, &f.sender, &1_000_000);

    // 100_000 over 1000s → flow rate 100/s.
    let id = c.create_stream(
        &f.sender,
        &f.recipient,
        &f.token,
        &100_000,
        &100,
        &false,
        &params(0),
    );

    f.env.ledger().set_timestamp(100);
    let before = c.get_stream(&id);
    let sender_token_before = balance(&f, &f.token, &f.sender);
    let sender_other_before = balance(&f, &f.other_token, &f.sender);
    let contract_other_before = balance(&f, &f.other_token, &f.contract);

    // A top-up denominated in a foreign token is rejected outright.
    let result = c.try_top_up(&id, &f.sender, &f.other_token, &50_000);
    assert_eq!(result, Err(Ok(StreamError::InvalidDuration)));

    // Nothing moved: stream state and both token balances are untouched, so
    // the single-token deposit/claimable ledger cannot be corrupted.
    let after = c.get_stream(&id);
    assert_eq!(after.deposit, before.deposit);
    assert_eq!(after.end_time, before.end_time);
    assert_eq!(after.status, before.status);
    assert_eq!(balance(&f, &f.token, &f.sender), sender_token_before);
    assert_eq!(
        balance(&f, &f.other_token, &f.sender),
        sender_other_before
    );
    assert_eq!(
        balance(&f, &f.other_token, &f.contract),
        contract_other_before
    );

    // Control: the same amount in the stream's own token is accepted, and it
    // extends the stream by exactly amount / flow_rate seconds.
    c.top_up(&id, &f.sender, &f.token, &50_000);
    let topped = c.get_stream(&id);
    assert_eq!(topped.deposit, 150_000);
    assert_eq!(topped.end_time, 1_500);
    assert_eq!(balance(&f, &f.token, &f.sender), sender_token_before - 50_000);
}

// ── Issue #1174 ─────────────────────────────────────────────────────────────

/// `clone_stream` with *both* overrides supplied funds the clone with exactly
/// `rate_override * duration_override`, independent of the source stream's own
/// deposit/rate relationship, with no rounding drift.
#[test]
fn clone_stream_with_both_overrides_funds_deposit_as_rate_times_duration() {
    let f = setup();
    let c = client(&f);
    f.env.ledger().set_timestamp(0);
    mint(&f, &f.token, &f.sender, &2_000_000);

    // Source: 1_000_000 over 1000s → 1000/s, deposit 1_000_000.
    let source = c.create_stream(
        &f.sender,
        &f.recipient,
        &f.token,
        &1_000_000,
        &1000,
        &false,
        &params(0),
    );

    f.env.ledger().set_timestamp(200);
    let sender_before = balance(&f, &f.token, &f.sender);

    let clone_id = c.clone_stream(
        &source,
        &f.sender,
        &None::<Address>,
        &None::<Address>,
        &Some(2_500i128),
        &Some(200u64),
    );

    let cloned = c.get_stream(&clone_id);
    let source_stream = c.get_stream(&source);

    // Deposit is exactly rate × duration.
    assert_eq!(cloned.deposit, 2_500 * 200);
    assert_eq!(cloned.flow_rate, 2_500);
    assert_eq!(cloned.start_time, 200);
    assert_eq!(cloned.end_time, 400);
    assert_eq!(cloned.end_time - cloned.start_time, 200);
    // The invariant the overrides must preserve, stated directly:
    assert_eq!(
        cloned.deposit,
        cloned.flow_rate * (cloned.end_time - cloned.start_time) as i128
    );

    // The clone does *not* inherit the source's deposit/rate pair.
    assert_ne!(cloned.deposit, source_stream.deposit);
    assert_ne!(cloned.flow_rate, source_stream.flow_rate);
    assert_eq!(source_stream.deposit, 1_000_000);

    // The sender funded exactly rate × duration — nothing more, nothing less.
    assert_eq!(sender_before - balance(&f, &f.token, &f.sender), 500_000);

    // At the clone's end the claimable equals the deposit exactly, so no
    // rounding dust was silently lost or invented along the way.
    f.env.ledger().set_timestamp(400);
    assert_eq!(c.get_claimable(&clone_id), 500_000);
    assert_eq!(
        c.get_claimable(&clone_id),
        cloned.flow_rate * (cloned.end_time - cloned.start_time) as i128
    );
}
