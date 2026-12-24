// Issue #1184 — cross-contract integration test: stream `sweep_fees`
// destination set to the treasury contract's address.
//
// `sweep_fees` moves accumulated protocol fees with a plain `token.transfer`,
// never via `treasury.deposit()`. When the destination is the treasury
// contract itself the tokens are physically received, but the treasury's
// internal per-token balance (`get_balance`) is not credited — a bare
// incoming transfer bypasses treasury's balance-tracking entirely. Only an
// explicit `deposit()` call (whether ever routed through by design or made
// manually after the sweep) is reflected in the recorded balance.
#![cfg(test)]

extern crate std;

use crate::{CreateStreamParams, SoroStreamContract, SoroStreamContractClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::{Client as TokenClient, StellarAssetClient},
    Address, Env,
};

struct Fixture {
    env: Env,
    contract: Address,
    token: Address,
    treasury: Address,
    sender: Address,
    recipient: Address,
}

/// Deploys the stream contract, a SAC token, and a real treasury contract;
/// wires admin, token whitelist, and a 10 % protocol fee (through the
/// mandatory 48 h timelock).
fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();
    env.cost_estimate().budget().reset_unlimited();
    env.ledger().set_timestamp(0);

    let contract = env.register(SoroStreamContract, ());
    let token_admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(token_admin)
        .address();
    let treasury = env.register(sorostream_treasury::TreasuryContract, ());
    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);

    let c = SoroStreamContractClient::new(&env, &contract);
    c.initialize(&sender, &soroban_sdk::String::from_str(&env, "1.0.0"));
    c.add_token_to_whitelist(&sender, &token);
    c.set_min_duration(&sender, &0u64);

    let treasury_c = sorostream_treasury::TreasuryContractClient::new(&env, &treasury);
    treasury_c.initialize(&sender);

    // Protocol fee changes are timelocked: propose, wait 48 h, commit.
    c.set_protocol_fee(&1_000u32); // 10 %
    env.ledger().set_timestamp(48 * 60 * 60);
    c.execute_fee_change();
    env.ledger().set_timestamp(0);

    Fixture {
        env,
        contract,
        token,
        treasury,
        sender,
        recipient,
    }
}

fn client(f: &Fixture) -> SoroStreamContractClient<'_> {
    SoroStreamContractClient::new(&f.env, &f.contract)
}

fn treasury_client(f: &Fixture) -> sorostream_treasury::TreasuryContractClient<'_> {
    sorostream_treasury::TreasuryContractClient::new(&f.env, &f.treasury)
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

fn token_balance(f: &Fixture, who: &Address) -> i128 {
    TokenClient::new(&f.env, &f.token).balance(who)
}

/// Creates a 1_000_000 / 1000 s linear stream, advances the ledger halfway,
/// and withdraws so a protocol fee accrues in the stream contract's own
/// reserve (the linear-vesting path uses `accumulate_fees`, leaving the
/// tokens inside this contract until `sweep_fees` moves them).
fn accrue_fee(f: &Fixture) -> i128 {
    let c = client(f);
    StellarAssetClient::new(&f.env, &f.token).mint(&f.sender, &1_000_000);

    let stream_id = c.create_stream(
        &f.sender,
        &f.recipient,
        &f.token,
        &1_000_000, // deposit
        &1_000,     // duration_seconds → flow_rate 1000/s
        &false,
        &params(0),
    );

    f.env.ledger().set_timestamp(500);
    c.withdraw(&stream_id, &f.recipient);

    // claimable = 500 * 1000 = 500_000; fee @ 10 % = 50_000
    let fee = c.get_fees_collected(&f.token);
    assert_eq!(fee, 50_000, "expected a 50_000 fee in the stream reserve");
    fee
}

// ── Issue #1184 ──────────────────────────────────────────────────────────────

/// `sweep_fees` with the treasury contract as destination: the plain token
/// transfer is received by the treasury address, but the treasury's recorded
/// balance is *not* updated (bypass). A subsequent explicit `deposit()` is
/// what finally reflects the amount in `get_balance`.
#[test]
fn sweep_fees_to_treasury_bypasses_internal_balance_until_deposit() {
    let f = setup();
    let c = client(&f);
    let t = treasury_client(&f);

    let fee = accrue_fee(&f);

    // Precondition: nothing swept yet; treasury holds no tokens and records 0.
    assert_eq!(token_balance(&f, &f.treasury), 0);
    assert_eq!(t.get_balance(&f.token), 0);

    // Sweep the accumulated fees *to the treasury contract's address*.
    c.sweep_fees(&f.token, &f.treasury);

    // The stream contract's reserve is drained…
    assert_eq!(c.get_fees_collected(&f.token), 0);

    // …and the plain transfer physically landed at the treasury address…
    assert_eq!(token_balance(&f, &f.treasury), fee);

    // …but treasury.deposit() was never invoked, so the treasury's internal
    // per-token balance still records nothing: the transfer bypassed
    // balance-tracking entirely.
    assert_eq!(t.get_balance(&f.token), 0);

    // Only an explicit deposit credits the recorded balance. (In production
    // this would be an operator call — or a future change routing sweep_fees
    // through treasury.deposit(); either way deposit() is what is reflected.)
    t.deposit(&f.token, &fee);
    assert_eq!(t.get_balance(&f.token), fee);

    // Real holdings and recorded balance now agree, so the treasury can
    // actually move the funds it believes it holds.
    assert_eq!(token_balance(&f, &f.treasury), fee);
    let recipient = Address::generate(&f.env);
    t.withdraw_treasury(&f.token, &fee, &recipient);
    assert_eq!(token_balance(&f, &recipient), fee);
    assert_eq!(t.get_balance(&f.token), 0);
    assert_eq!(token_balance(&f, &f.treasury), 0);
}

/// Contrast case: sweeping to a non-treasury address leaves the treasury
/// contract untouched entirely — no tokens, no recorded balance.
#[test]
fn sweep_fees_to_plain_address_leaves_treasury_untouched() {
    let f = setup();
    let c = client(&f);
    let t = treasury_client(&f);

    let fee = accrue_fee(&f);
    let destination = Address::generate(&f.env);

    c.sweep_fees(&f.token, &destination);

    assert_eq!(token_balance(&f, &destination), fee);
    assert_eq!(token_balance(&f, &f.treasury), 0);
    assert_eq!(t.get_balance(&f.token), 0);
    assert_eq!(c.get_fees_collected(&f.token), 0);
}
