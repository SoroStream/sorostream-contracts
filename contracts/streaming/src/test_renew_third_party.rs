//! Issue — renew() third-party caller test
//!
//! The doc comment on `renew()` states:
//!   "The sender must maintain enough token allowance for this renewal;
//!    any caller may then trigger it."
//!
//! This module contains a single regression test that verifies that an address
//! which is neither the stream sender nor the recipient can successfully call
//! `renew()`, provided the sender has pre-authorised the contract to spend at
//! least `stream.deposit` tokens on their behalf via a token allowance.
//!
//! The test confirms:
//!   1. `renew()` succeeds when called by an unrelated third address.
//!   2. The fresh deposit is pulled from the **sender's** balance (not the
//!      keeper's), via `transfer_from` against the sender's allowance.
//!   3. The keeper's own token balance is unchanged after the call.
//!   4. The new cycle's start_time == old end_time (accounting preserved).

#[cfg(test)]
mod tests {
    use super::*;
    use soroban_sdk::{
        testutils::{Address as _, Ledger, LedgerInfo},
        token::{Client as TokenClient, StellarAssetClient},
        Address, Env,
    };

    // ── helpers ──────────────────────────────────────────────────────────────

    struct TestCtx {
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        contract: Address,
    }

    impl TestCtx {
        fn new() -> Self {
            let env = Env::default();
            env.mock_all_auths();

            let token_admin = Address::generate(&env);
            let token = env
                .register_stellar_asset_contract_v2(token_admin.clone())
                .address();

            let sender = Address::generate(&env);
            let recipient = Address::generate(&env);

            // Mint enough for two stream cycles.
            StellarAssetClient::new(&env, &token).mint(&sender, &2_000);

            let contract = env.register(StreamingContract, ());

            Self { env, sender, recipient, token, contract }
        }

        fn client(&self) -> StreamingContractClient<'_> {
            StreamingContractClient::new(&self.env, &self.contract)
        }

        fn token_client(&self) -> TokenClient<'_> {
            TokenClient::new(&self.env, &self.token)
        }

        fn set_time(&self, ts: u64) {
            self.env.ledger().set(LedgerInfo {
                timestamp: ts,
                ..self.env.ledger().get()
            });
        }

        fn seq(&self) -> u32 {
            self.env.ledger().get().sequence_number
        }

        /// Grant the contract a `transfer_from` allowance from the sender so
        /// that `renew()` can pull the renewal deposit.
        fn grant_renewal_allowance(&self, amount: i128) {
            self.token_client().approve(
                &self.sender,
                &self.contract,
                &amount,
                &(self.seq() + 1_000_000),
            );
        }
    }

    // ── Test ─────────────────────────────────────────────────────────────────

    /// An unrelated third address (not sender, not recipient) calls `renew()`
    /// directly and the call succeeds purely on the strength of the sender's
    /// pre-authorised `transfer_from` allowance.
    ///
    /// Acceptance criteria
    /// ───────────────────
    /// • `renew()` returns without error when called by the keeper address.
    /// • The renewed stream's `start_time` equals the previous `end_time`.
    /// • The renewal deposit was pulled from the **sender's** token balance.
    /// • The keeper's own token balance is unchanged (the keeper paid nothing).
    #[test]
    fn test_unrelated_third_address_can_trigger_renew_via_sender_allowance() {
        let t = TestCtx::new();
        let client = t.client();

        // ── Setup ────────────────────────────────────────────────────────────
        // Stream: 1_000 tokens over 1_000 seconds → flow_rate = 1 token/s.
        let start = t.env.ledger().timestamp();
        let end = start + 1_000;

        let stream_id = client.create_stream(
            &t.sender,
            &t.recipient,
            &t.token,
            &1_000_i128,
            &start,
            &end,
            &true, // auto_renew = true
        );

        // The sender pre-authorises the contract to pull 1_000 tokens (one
        // renewal cycle's worth).
        t.grant_renewal_allowance(1_000);

        // Record the sender's balance before renewal.
        let sender_balance_before = t.token_client().balance(&t.sender);

        // Create a keeper address that is unrelated to both sender and recipient.
        let keeper = Address::generate(&t.env);

        // The keeper holds zero tokens.
        assert_eq!(
            t.token_client().balance(&keeper),
            0,
            "keeper must start with zero balance"
        );

        // ── Act ──────────────────────────────────────────────────────────────
        // Advance the ledger to end_time so the stream is eligible for renewal.
        t.set_time(end);

        // Strip all mock auths so only pre-approved token allowances are in
        // play — this confirms the keeper needs no special authorisation.
        t.env.mock_auths(&[]);

        // The keeper calls renew(). No error expected.
        client.renew(&stream_id);

        // ── Assert ───────────────────────────────────────────────────────────
        let stream = client.get_stream(&stream_id);

        // 1. Renewed cycle begins exactly at the previous end_time.
        assert_eq!(
            stream.start_time, end,
            "renewed stream.start_time must equal previous end_time (not 'now')"
        );
        assert_eq!(
            stream.end_time,
            end + 1_000,
            "renewed stream.end_time must be start_time + original duration"
        );

        // 2. Fresh deposit was pulled from the sender's balance.
        let sender_balance_after = t.token_client().balance(&t.sender);
        assert_eq!(
            sender_balance_before - sender_balance_after,
            1_000,
            "renewal deposit of 1_000 tokens must come from the sender's balance"
        );

        // 3. The keeper's balance is completely unchanged.
        assert_eq!(
            t.token_client().balance(&keeper),
            0,
            "keeper's balance must be unchanged after triggering renewal"
        );

        // 4. The renewed cycle's claimed counter is reset.
        assert_eq!(stream.claimed, 0, "claimed must be reset to 0 after renewal");
    }
}
