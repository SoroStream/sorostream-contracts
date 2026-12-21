//! SoroStream — a Soroban streaming payment contract.
//!
//! Features
//! ─────────
//! • create_stream / claim / cancel — core payment stream lifecycle
//! • renew — pull-based auto-renewal (fix for issue #8)
//! • get_reputation / (internal) increment_reputation — reputation scoring
//! • propose_stream / approve_proposal / discard_proposal — 2-of-2 multisig flow

#![no_std]

#[cfg(test)]
extern crate std;

mod errors;
mod storage;
mod types;

#[cfg(test)]
mod test;
#[cfg(test)]
mod test_renew_third_party; // renew() callable by unrelated third address via sender allowance

pub use types::{DataKey, Stream, StreamProposal};

use crate::errors::StreamingError;
use soroban_sdk::{contract, contractimpl, token, Address, Env, Symbol};

#[contract]
pub struct StreamingContract;

#[contractimpl]
impl StreamingContract {
    // ─────────────────────────────────────────────────────────────────────────
    //  Core stream lifecycle
    // ─────────────────────────────────────────────────────────────────────────

    /// Create a new payment stream.
    ///
    /// `deposit` must be exactly divisible by `(end_time - start_time)` so that
    /// `rate_per_second` is a whole integer.
    pub fn create_stream(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        deposit: i128,
        start_time: u64,
        end_time: u64,
        auto_renew: bool,
    ) -> u64 {
        sender.require_auth();

        // Prevent self-loop streams: the contract itself cannot be the sender.
        // A self-referential stream would exhaust gas or cause undefined behaviour
        // because the contract would be transferring tokens to/from itself.
        assert!(
            sender != env.current_contract_address(),
            "Error::InvalidSender: sender must not be the contract itself"
        );

        assert!(end_time > start_time, "end_time must be after start_time");
        assert!(deposit > 0, "deposit must be positive");

        let duration = (end_time - start_time) as i128;
        assert!(
            deposit % duration == 0,
            "deposit must be exactly divisible by duration"
        );

        let rate_per_second = deposit / duration;

        // Pull deposit from sender into the contract.
        token::Client::new(&env, &token).transfer(
            &sender,
            &env.current_contract_address(),
            &deposit,
        );

        // Derive a pseudo-random stream ID from a SHA-256 hash of
        // (sender ‖ recipient ‖ start_time ‖ nonce) so that IDs are
        // non-sequential and an attacker cannot enumerate all streams.
        // The monotonic nonce prevents collisions for same-block creations.
        let nonce = storage::next_nonce(&env);
        let stream_id = storage::derive_stream_id_with_collision_handling(
            &env,
            &sender,
            &recipient,
            start_time,
            nonce,
        );

        storage::save_stream(
            &env,
            stream_id,
            &Stream {
                sender,
                recipient,
                token,
                deposit,
                claimed: 0,
                rate_per_second,
                start_time,
                end_time,
                auto_renew,
                cancelled: false,
            },
        );
        stream_id
    }

    /// Creates a new payment stream funded by a distinct sponsor address.
    ///
    /// The `sponsor` pays the deposit while `sender` remains the stream controller
    /// (the one who can cancel or renew). The sponsor must explicitly authorise
    /// this call; without `sponsor.require_auth()` an attacker could create funded
    /// streams debited from a third party without their consent (issue #626).
    ///
    /// # Panics
    /// Panics with `Error::Unauthorized` if the Soroban auth context does not
    /// contain a valid signature from `sponsor`.
    pub fn sponsor_stream(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        deposit: i128,
        start_time: u64,
        end_time: u64,
        auto_renew: bool,
        sponsor: Address,
    ) -> u64 {
        // Both the sender and the sponsor must authorise this call.
        // The sponsor auth is the critical gate: it prevents an attacker from
        // creating a stream funded by an address that did not consent.
        sender.require_auth();
        sponsor.require_auth();

        assert!(sender != env.current_contract_address(), "Error::InvalidSender: sender must not be the contract itself");

        assert!(end_time > start_time, "end_time must be after start_time");
        assert!(deposit > 0, "deposit must be positive");

        let duration = (end_time - start_time) as i128;
        assert!(
            deposit % duration == 0,
            "deposit must be exactly divisible by duration"
        );

        let rate_per_second = deposit / duration;

        // The sponsor funds the escrow; the sender controls the stream lifecycle.
        token::Client::new(&env, &token).transfer(
            &sponsor,
            &env.current_contract_address(),
            &deposit,
        );

        let nonce = storage::next_nonce(&env);
        let stream_id = storage::derive_stream_id_with_collision_handling(
            &env,
            &sender,
            &recipient,
            start_time,
            nonce,
        );

        storage::save_stream(
            &env,
            stream_id,
            &Stream {
                sender,
                recipient,
                token,
                deposit,
                claimed: 0,
                rate_per_second,
                start_time,
                end_time,
                auto_renew,
                cancelled: false,
            },
        );
        stream_id
    }

    /// Claim all vested tokens up to the current timestamp.
    /// Emits `StreamWithdrawn` with recipient, token, claim amount, and updated
    /// cumulative claimed amount; the stream ID is the second event topic.
    ///
    /// When this claim completes a one-shot stream (`auto_renew == false`), i.e.
    /// the stream has ended and its whole deposit is now claimed, the sender's
    /// reputation is credited (#944). Auto-renewing streams are credited by
    /// `renew` instead, so a cycle is never counted twice.
    pub fn claim(env: Env, stream_id: u64) -> Result<i128, StreamingError> {
        if !storage::stream_id_exists(&env, stream_id) {
            return Err(StreamingError::StreamNotFound);
        }
        let mut stream = storage::get_stream(&env, stream_id);
        stream.recipient.require_auth();

        assert!(!stream.cancelled, "stream is cancelled");

        let claimable = Self::_claimable(&env, &stream);
        assert!(claimable > 0, "nothing to claim");

        stream.claimed += claimable;
        storage::save_stream(&env, stream_id, &stream);

        // Natural completion of a one-shot stream: ended and fully claimed.
        // `claimed` reaches `deposit` at most once ("nothing to claim" stops
        // later calls), so this credits each stream exactly once.
        let completed = !stream.auto_renew
            && env.ledger().timestamp() >= stream.end_time
            && stream.claimed >= stream.deposit;
        let sender = stream.sender.clone();

        token::Client::new(&env, &stream.token).transfer(
            &env.current_contract_address(),
            &stream.recipient,
            &claimable,
        );
        env.events().publish(
            (Symbol::new(&env, "StreamWithdrawn"), stream_id),
            (stream.recipient, stream.token, claimable, stream.claimed),
        );
        if completed {
            storage::increment_reputation(&env, &sender);
        }
        Ok(claimable)
    }

    /// Cancel a stream. Vested tokens go to recipient; remainder goes back to sender.
    /// Emits `StreamCancelled` with sender, recipient, token, vested amount, and refund.
    /// Cancelled streams decrement the sender's reputation score.
    pub fn cancel(env: Env, stream_id: u64) -> Result<(), StreamingError> {
        if !storage::stream_id_exists(&env, stream_id) {
            return Err(StreamingError::StreamNotFound);
        }
        let mut stream = storage::get_stream(&env, stream_id);
        stream.sender.require_auth();

        assert!(!stream.cancelled, "stream already cancelled");

        let claimable = Self::_claimable(&env, &stream);
        let refund = stream
            .deposit
            .saturating_sub(stream.claimed)
            .saturating_sub(claimable);

        stream.cancelled = true;
        storage::save_stream(&env, stream_id, &stream);

        let token_client = token::Client::new(&env, &stream.token);
        if claimable > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &stream.recipient,
                &claimable,
            );
        }
        if refund > 0 {
            token_client.transfer(&env.current_contract_address(), &stream.sender, &refund);
        }
        // Decrement reputation for stream cancellation to penalize bad-faith stream churn.
        storage::decrement_reputation(&env, &stream.sender);
        env.events().publish(
            (Symbol::new(&env, "StreamCancelled"), stream_id),
            (stream.sender, stream.recipient, stream.token, claimable, refund),
        );
        Ok(())
    }

    /// Pull-based auto-renewal (issue #8 fix, with keeper authorization in #821).
    ///
    /// Must be called at or after `end_time`. The renewed stream's `start_time`
    /// is exactly the previous `end_time` (not `now`), preserving correct
    /// accounting. The sender must maintain enough token allowance for this
    /// renewal; any caller may then trigger it.
    ///
    /// Note on back-to-back renewals:
    /// `renew()` has no rate-limiting cap or minimum elapsed cooldown between renewal cycles
    /// beyond `env.ledger().timestamp() >= stream.end_time`. If a stream's duration is short or
    /// multiple renewal intervals have elapsed, `renew()` may be invoked repeatedly in rapid
    /// succession as long as the sender's allowance and token balance remain sufficient for each
    /// fresh deposit pull via `transfer_from`. This allows streams that fell behind real time
    /// to catch up to the current ledger timestamp without requiring manual contract interventions.
    ///
    /// Emits `StreamRenewed` with participants, token, flushed vested amount,
    /// renewed deposit, and the next cycle's start and end times.
    pub fn renew(env: Env, stream_id: u64) -> Result<(), StreamingError> {
        if !storage::stream_id_exists(&env, stream_id) {
            return Err(StreamingError::StreamNotFound);
        }
        let mut stream = storage::get_stream(&env, stream_id);

        assert!(
            stream.auto_renew,
            "auto_renew is not enabled for this stream"
        );
        assert!(!stream.cancelled, "stream is cancelled");
        assert!(
            env.ledger().timestamp() >= stream.end_time,
            "stream has not expired yet"
        );

        // Flush any unclaimed vested balance to recipient first.
        let claimable = Self::_claimable(&env, &stream);
        if claimable > 0 {
            stream.claimed += claimable;
            token::Client::new(&env, &stream.token).transfer(
                &env.current_contract_address(),
                &stream.recipient,
                &claimable,
            );
        }

        // Pull a fresh deposit for the next cycle.
        token::Client::new(&env, &stream.token).transfer_from(
            &env.current_contract_address(),
            &stream.sender,
            &env.current_contract_address(),
            &stream.deposit,
        );

        // ── Critical: new start_time == old end_time, NOT now ──────────────
        let duration = stream.end_time - stream.start_time;
        stream.start_time = stream.end_time;
        stream.end_time = stream.start_time + duration;
        stream.claimed = 0;

        storage::save_stream(&env, stream_id, &stream);

        env.events().publish(
            (Symbol::new(&env, "StreamRenewed"), stream_id),
            (
                stream.sender.clone(),
                stream.recipient.clone(),
                stream.token.clone(),
                claimable,
                stream.deposit,
                stream.start_time,
                stream.end_time,
            ),
        );

        // Reputation is incremented on each successful natural-completion + renewal.
        storage::increment_reputation(&env, &stream.sender);
        Ok(())
    }

    // ─────────────────────────────────────────────────────────────────────────
    //  Reputation
    // ─────────────────────────────────────────────────────────────────────────

    /// Return the reputation score for a sender address.
    ///
    /// The score increments once for each stream cycle that completes naturally
    /// without being cancelled (#944):
    /// - one-shot streams (`auto_renew == false`): when `claim` withdraws the
    ///   last of the deposit after `end_time`;
    /// - auto-renewing streams: on each successful `renew`.
    ///
    /// `cancel` decrements it.
    pub fn get_reputation(env: Env, sender: Address) -> u64 {
        storage::get_reputation(&env, &sender)
    }

    // ─────────────────────────────────────────────────────────────────────────
    //  2-of-2 multisig stream creation
    // ─────────────────────────────────────────────────────────────────────────

    /// Propose a stream that requires a co-signer's approval before activation.
    ///
    /// The sender's deposit is held by the contract. If the co-signer does not
    /// approve within `approval_window_ledgers` ledgers, anyone can call
    /// `discard_proposal` to return the deposit. Before expiry, only the sender
    /// can retract the proposal.
    ///
    /// # Approval Window
    /// The `approval_window_ledgers` parameter specifies a ledger-sequence-based
    /// timeout: the proposal expires after `env.ledger().sequence() + approval_window_ledgers`.
    /// **There is no parallel wall-clock timeout.** Ledger production rate is not
    /// perfectly constant (typically ~6 seconds on average in Soroban mainnet, but
    /// can vary significantly). Integrators reasoning in wall-clock time should
    /// convert the approval window accordingly. For example, to allow 1 hour:
    /// - Assume typical ~6-second ledger time: 1 hour ÷ 6s/ledger ≈ 600 ledgers
    /// - Use a safety margin; e.g., request 500–600 ledgers depending on risk tolerance
    pub fn propose_stream(
        env: Env,
        sender: Address,
        recipient: Address,
        token: Address,
        deposit: i128,
        duration: u64,
        auto_renew: bool,
        cosigner: Address,
        approval_window_ledgers: u32,
    ) -> u64 {
        sender.require_auth();

        assert!(sender != env.current_contract_address(), "Error::InvalidSender: sender must not be the contract itself");

        assert!(duration > 0, "duration must be positive");
        assert!(deposit > 0, "deposit must be positive");
        assert!(
            deposit % (duration as i128) == 0,
            "deposit must be exactly divisible by duration"
        );
        assert!(
            approval_window_ledgers > 0,
            "approval window must be positive"
        );

        let rate_per_second = deposit / (duration as i128);

        // Escrow the deposit immediately.
        token::Client::new(&env, &token).transfer(
            &sender,
            &env.current_contract_address(),
            &deposit,
        );

        let expiry_ledger = env.ledger().sequence() + approval_window_ledgers;
        let proposal_id = storage::next_proposal_id(&env);
        storage::save_proposal(
            &env,
            proposal_id,
            &StreamProposal {
                sender,
                recipient,
                token,
                deposit,
                rate_per_second,
                duration,
                auto_renew,
                cosigner,
                expiry_ledger,
            },
        );
        proposal_id
    }

    /// Co-signer approves a pending proposal, activating the stream.
    ///
    /// The stream's `start_time` is set to the current ledger timestamp at the
    /// moment of approval.
    ///
    /// # Note on Self-Cosigning
    /// The contract does not enforce that `cosigner ≠ sender`. A sender can propose
    /// a stream naming themselves as the cosigner, then approve their own proposal
    /// unilaterally. If the 2-of-2 flow should strictly require two distinct parties,
    /// integrators must validate `sender ≠ cosigner` on the client side.
    pub fn approve_proposal(env: Env, proposal_id: u64) -> u64 {
        let proposal = storage::get_proposal(&env, proposal_id);
        proposal.cosigner.require_auth();

        assert!(
            env.ledger().sequence() <= proposal.expiry_ledger,
            "proposal has expired"
        );

        let start_time = env.ledger().timestamp();
        let end_time = start_time + proposal.duration;

        // Same non-enumerable ID derivation as create_stream/sponsor_stream.
        let nonce = storage::next_nonce(&env);
        let stream_id = storage::derive_stream_id_with_collision_handling(
            &env,
            &proposal.sender,
            &proposal.recipient,
            start_time,
            nonce,
        );

        storage::save_stream(
            &env,
            stream_id,
            &Stream {
                sender: proposal.sender,
                recipient: proposal.recipient,
                token: proposal.token,
                deposit: proposal.deposit,
                claimed: 0,
                rate_per_second: proposal.rate_per_second,
                start_time,
                end_time,
                auto_renew: proposal.auto_renew,
                cancelled: false,
            },
        );

        storage::remove_proposal(&env, proposal_id);
        stream_id
    }

    /// Discard an expired (or otherwise unwanted) proposal and return the deposit.
    ///
    /// Before expiry, only the original sender can discard the proposal. After
    /// expiry, anyone can call this method to return the escrowed deposit to the
    /// sender.
    pub fn discard_proposal(env: Env, proposal_id: u64, caller: Address) {
        let proposal = storage::get_proposal(&env, proposal_id);
        let expired = env.ledger().sequence() > proposal.expiry_ledger;
        if !expired {
            assert!(
                caller == proposal.sender,
                "Error::Unauthorized: only the original proposer can cancel this proposal"
            );
            caller.require_auth();
        }

        // Return escrowed deposit to sender.
        token::Client::new(&env, &proposal.token).transfer(
            &env.current_contract_address(),
            &proposal.sender,
            &proposal.deposit,
        );

        storage::remove_proposal(&env, proposal_id);
    }

    /// Allows the cosigner to explicitly decline a pending proposal before expiry,
    /// immediately refunding the escrowed deposit to the sender (#945).
    pub fn reject_proposal(env: Env, proposal_id: u64, cosigner: Address) {
        cosigner.require_auth();
        let proposal = storage::get_proposal(&env, proposal_id);
        assert!(
            cosigner == proposal.cosigner,
            "Error::Unauthorized: only the designated cosigner can reject this proposal"
        );

        token::Client::new(&env, &proposal.token).transfer(
            &env.current_contract_address(),
            &proposal.sender,
            &proposal.deposit,
        );

        storage::remove_proposal(&env, proposal_id);
    }

    // ─────────────────────────────────────────────────────────────────────────
    //  Read-only queries
    // ─────────────────────────────────────────────────────────────────────────

    pub fn get_stream(env: Env, stream_id: u64) -> Result<Stream, StreamingError> {
        if !storage::stream_id_exists(&env, stream_id) {
            return Err(StreamingError::StreamNotFound);
        }
        Ok(storage::get_stream(&env, stream_id))
    }

    pub fn get_claimable(env: Env, stream_id: u64) -> Result<i128, StreamingError> {
        if !storage::stream_id_exists(&env, stream_id) {
            return Err(StreamingError::StreamNotFound);
        }
        let stream = storage::get_stream(&env, stream_id);
        Ok(Self::_claimable(&env, &stream))
    }

    pub fn get_proposal(env: Env, proposal_id: u64) -> Result<StreamProposal, StreamingError> {
        if !storage::proposal_exists(&env, proposal_id) {
            return Err(StreamingError::ProposalNotFound);
        }
        Ok(storage::get_proposal(&env, proposal_id))
    }

    /// Extend a stream's persistent storage lifetime for a stream that is
    /// still actively queried but has not otherwise been written recently.
    /// Anyone may call this entry point.
    pub fn bump_ttl(env: Env, stream_id: u64) -> Result<(), StreamingError> {
        if !storage::stream_id_exists(&env, stream_id) {
            return Err(StreamingError::StreamNotFound);
        }
        let new_expiry_ledger = storage::bump_stream_ttl(&env, stream_id);
        env.events().publish(
            (Symbol::new(&env, "TtlBumped"), stream_id),
            new_expiry_ledger,
        );
        Ok(())
    }

    // ─────────────────────────────────────────────────────────────────────────
    //  Internal helpers
    // ─────────────────────────────────────────────────────────────────────────

    fn _claimable(env: &Env, stream: &Stream) -> i128 {
        if stream.cancelled {
            return 0;
        }
        let now = env.ledger().timestamp();
        if now <= stream.start_time {
            return 0;
        }
        let effective = now.min(stream.end_time);
        let elapsed = (effective - stream.start_time) as i128;
        let vested = elapsed * stream.rate_per_second;
        (vested - stream.claimed).max(0)
    }
}
