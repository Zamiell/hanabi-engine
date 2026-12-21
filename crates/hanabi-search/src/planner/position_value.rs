//! Resource and opportunity values at a forecast checkpoint, and the
//! pairwise preferences between them.

use hanabi_core::MAX_SCORE;

use super::types::ExposedChopCards;

/// Observable resources and conditional opportunities, not a sampled world.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProjectedPositionValue {
    pub score: u8,
    pub clues: u8,
    pub exposed_critical_chops: u8,
    /// Chops holding a still-needed card of which the observer knows no
    /// other copy: discarding it risks the other copy being at the bottom of
    /// the deck. The observer's own exactly-known cards count as copies.
    pub exposed_bottom_deck_chops: u8,
    /// Those chop cards, so a comparison can tell a risk one line took from
    /// the same risk another line only postponed.
    pub exposed_bottom_deck_chop_cards: ExposedChopCards,
    pub blocked_clued_cards: u8,
    pub secured_future_plays: u8,
    /// Distinct future points established by owner knowledge, with every
    /// predecessor already played or established too. Unlike secured cards,
    /// these do not need another identity/connection clue to become plays.
    pub committed_future_plays: u8,
    /// Useful identities established for their owners, including cards whose
    /// predecessors still need to be obtained. Never counted as ready plays.
    pub identified_future_plays: u8,
    pub secured_card_quality: crate::SecuredCardQuality,
    /// Needed cards newly exposed by a worsening chop-protection exchange,
    /// including behind a queued play. Not an executed discard.
    pub exposed_chop_quality: crate::SecuredCardQuality,
    pub protected_bottom_deck_risks: u8,
    pub visible_successors: u8,
    pub finesse_opportunities: u8,
    /// Presence (0 or 1) of a checked hidden-successor alternative. Independent
    /// alternatives are not counted as simultaneous plays or probabilities.
    pub conditional_successors: u8,
    /// Bounded near-term reserve: a productive clue plus known save/repair needs.
    pub clue_demand: u8,
    pub save_pressure: u8,
    pub foregone_touch_opportunities: u8,
    /// Visible, unpromised playable identities currently on finesse position.
    /// Opportunities, not secured points or assumptions about blank draws.
    pub playable_finesse_opportunities: u8,
    /// Pang of Guilt: directly consuming an available positional blind play.
    pub foregone_blind_plays: u8,
    /// Known plays held by teammates whose chop is a Bottom Deck Risk card
    /// (useful, with no other visible copy): turns before that chop must go.
    pub bottom_deck_chop_runway: u8,
    /// A saved connector could support a clue through a hidden successor.
    /// An option only, not an established card identity or future point.
    pub conditional_prompt_chains: u8,
}

impl ProjectedPositionValue {
    /// At the same elapsed turn, realized points and executable commitments
    /// outrank manufacturing surplus tokens. With that work preserved, useful
    /// identity clarification is also progress, without being counted as an
    /// executable point or excusing an earlier critical Save.
    pub(super) fn productive_preference(self, other: Self) -> bool {
        if self.occupies_bottom_deck_chop(other) {
            return true;
        }
        self.preserves_funded_progress(other)
            && !other.occupies_bottom_deck_chop(self)
            && (self.score > other.score
                // Clarification alone is not enough to bring a critical Save
                // forward. Funding covers its token cost, not its timing cost.
                || (self.committed_future_plays > other.committed_future_plays
                    && self.exposed_critical_chops <= other.exposed_critical_chops)
                || (self.score.saturating_add(self.identified_future_plays)
                    > other.score.saturating_add(other.identified_future_plays)
                    && self.exposed_critical_chops <= other.exposed_critical_chops
                    && self.foregone_touch_opportunities <= other.foregone_touch_opportunities))
    }

    /// A clue given instead of a play leads only in timing when the play's
    /// line has the same plays scored or committed, at least as many clue
    /// tokens, and nothing more exposed. User ruling, p4v0s2 #8: Alice plays
    /// her known blue 1 rather than clue blue to Cathy first, because cluing
    /// first gains nothing overall.
    pub(super) fn leads_only_in_timing(self, play: Self) -> bool {
        self.score.saturating_add(self.committed_future_plays)
            <= play.score.saturating_add(play.committed_future_plays)
            && self.clues <= play.clues
            && self.exposed_critical_chops >= play.exposed_critical_chops
            && self.exposed_bottom_deck_chops >= play.exposed_bottom_deck_chops
            && self.save_pressure >= play.save_pressure
    }

    /// A deferred but committed point equals a realized one when it keeps a
    /// teammate busy before they must discard a Bottom Deck Risk chop. In
    /// p4v0s2 #13 (user ruling), Alice's Gentleman's Discard gives Bob a known
    /// purple 4; playing it herself leaves Bob only green 2 and yellow 1
    /// before he discards his blue 4.
    pub(super) fn occupies_bottom_deck_chop(self, other: Self) -> bool {
        // At most one point deferred, never a broader tempo loss.
        self.bottom_deck_chop_runway > other.bottom_deck_chop_runway
            && self.score.saturating_add(1) >= other.score
            && self.clues >= other.clues
            && self.score.saturating_add(self.committed_future_plays)
                >= other.score.saturating_add(other.committed_future_plays)
            && self.score.saturating_add(self.secured_future_plays)
                >= other.score.saturating_add(other.secured_future_plays)
            && self.exposed_critical_chops <= other.exposed_critical_chops
            && self.save_pressure <= other.save_pressure
            && other
                .exposed_chop_quality
                .no_worse_than(self.exposed_chop_quality)
    }

    /// Apply after scheduled five refunds when an action draws before a later
    /// clue. A possible replacement can disrupt that clue (p4v0s9 T32), so
    /// clarification alone cannot dominate current work at greater clue cost.
    /// This does not penalize two immediate clues or assume a particular draw.
    pub(super) fn preserves_clarification_funding(self, other: Self) -> bool {
        self.score > other.score
            || self.committed_future_plays > other.committed_future_plays
            || self.clues.saturating_sub(self.clue_demand)
                >= other.clues.saturating_sub(other.clue_demand)
    }

    pub(super) fn preserves_funded_progress(self, other: Self) -> bool {
        // A funded pending critical Save is an obligation, not a lost card.
        // Allow only the excess pending Saves to account for a protection
        // deficit. This never adds executable points or changes reported facts.
        let pending = self
            .exposed_critical_chops
            .saturating_sub(other.exposed_critical_chops);
        // Only the preferred line must fund its own pending clues. The other
        // line's shortfall cannot make this line's progress worse: requiring
        // both to be funded made a funded line incomparable with an unfunded
        // one (p4v0s1 #24 Chop Move Ignition branch, red's line at 0 tokens).
        self.clues >= self.clue_demand
            && self.score >= other.score
            && self.score.saturating_add(self.committed_future_plays)
                >= other.score.saturating_add(other.committed_future_plays)
            // The reserve already charges every pending critical Save.
            // Do not charge the same fully funded obligation again merely
            // because one line reaches the exposed chop earlier (reviewed
            // p4v0s1 turn 35). Actual losses are compared independently.
            && self.clue_demand >= self.exposed_critical_chops
            && other.clue_demand >= other.exposed_critical_chops
            && other
                .exposed_chop_quality
                .no_worse_than(self.exposed_chop_quality)
            && self.protected_bottom_deck_risks.saturating_add(pending) >= other.protected_bottom_deck_risks
            && self.score.saturating_add(self.secured_future_plays).saturating_add(pending)
                >= other.score.saturating_add(other.secured_future_plays)
            && self.save_pressure <= other.save_pressure
    }
    pub(super) fn funded_completion_reserve(self, rotation: u8) -> Option<u8> {
        if rotation == 0
            || self.score.saturating_add(self.secured_future_plays) != MAX_SCORE
            || self.blocked_clued_cards != 0
            || self.exposed_critical_chops != 0
        {
            return None;
        }
        // Even waiting a complete rotation between each secured play needs
        // at most this many Burns. Do not reward discards for surplus tokens
        // after this conservative reserve has already been funded.
        Some(
            self.clue_demand
                .max(self.secured_future_plays.saturating_mul(rotation - 1)),
        )
    }
    /// At equal immediate resources, protecting an additional endangered
    /// future play is progress even if that newly saved card cannot play yet.
    /// Do not waive existing congestion: only the additional secured cards
    /// may account for the increase in blocked cards.
    pub(super) fn protection_development_preference(self, other: Self) -> bool {
        self.score == other.score
            && other
                .exposed_chop_quality
                .no_worse_than(self.exposed_chop_quality)
            && self.clues >= other.clues
            && self.secured_future_plays > other.secured_future_plays
            && self.protected_bottom_deck_risks > other.protected_bottom_deck_risks
            && self.exposed_critical_chops < other.exposed_critical_chops
            && self
                .blocked_clued_cards
                .saturating_sub(other.blocked_clued_cards)
                <= self.secured_future_plays - other.secured_future_plays
            && self.visible_successors >= other.visible_successors
            && self.save_pressure <= other.save_pressure
            && self.foregone_touch_opportunities <= other.foregone_touch_opportunities
    }
    /// Heuristic access comparison at a common turn, not a proof of score.
    /// A ready positional card can be obtained efficiently; surplus tokens
    /// need not beat that opportunity or an already secured future play.
    pub(crate) fn development_preference(
        self,
        other: Self,
        discards: u8,
        other_discards: u8,
    ) -> bool {
        let demand = self.clue_demand.max(other.clue_demand);
        let accessible = |value: Self| {
            value
                .secured_future_plays
                .saturating_add(value.playable_finesse_opportunities)
        };
        self.score == other.score
            && other
                .exposed_chop_quality
                .no_worse_than(self.exposed_chop_quality)
            && accessible(self) >= accessible(other)
            && self.exposed_critical_chops <= other.exposed_critical_chops
            && self.blocked_clued_cards <= other.blocked_clued_cards
            && self.save_pressure <= other.save_pressure
            && self.foregone_touch_opportunities <= other.foregone_touch_opportunities
            && self.clues.min(demand) >= other.clues.min(demand)
            && self.playable_finesse_opportunities >= other.playable_finesse_opportunities
            && (accessible(self) > accessible(other)
                || self.clues.min(demand) > other.clues.min(demand)
                || self.playable_finesse_opportunities > other.playable_finesse_opportunities
                || (self.secured_future_plays >= other.secured_future_plays
                    && discards < other_discards))
    }
    pub(super) fn without_speculative_finesse(mut self) -> Self {
        self.playable_finesse_opportunities = 0;
        self.finesse_opportunities = 0;
        self.conditional_successors = 0;
        self.clue_demand = 0;
        self
    }

    /// Compare developed points at equal elapsed time, including held useful
    /// cards. This is a strategic preference, not a guaranteed-score proof.
    /// A surplus refund must not outweigh an additional developed card; only
    /// new secured cards may account for additional hand congestion.
    /// Held cards do not compensate for less realized progress at this cutoff.
    /// Otherwise a one-action clue frontier can indefinitely postpone an
    /// available play merely by adding another card to the team's queue.
    /// This guards the development shortcut, not the general clue/play order:
    /// a clue can still win on safety, policy, or its longer observed line.
    pub(super) fn developed_points_preference(self, other: Self) -> bool {
        // A critical Save the other line has funded but not yet given is an
        // obligation, not a card this line developed and the other did not
        // (p4v0s9 #20: Cathy's blue 5 is saved one action later, with five
        // clue tokens in hand). `preserves_funded_progress` allows the same.
        let pending = if other.clue_demand >= other.exposed_critical_chops {
            other
                .exposed_critical_chops
                .saturating_sub(self.exposed_critical_chops)
        } else {
            0
        };
        self.score >= other.score
            && other
                .exposed_chop_quality
                .no_worse_than(self.exposed_chop_quality)
            && self.score.saturating_add(self.secured_future_plays)
                > other
                    .score
                    .saturating_add(other.secured_future_plays)
                    .saturating_add(pending)
            && self.clues >= self.clue_demand
            && other.clues >= other.clue_demand
            && self.exposed_critical_chops <= other.exposed_critical_chops
            && self.save_pressure <= other.save_pressure
            && self.foregone_touch_opportunities <= other.foregone_touch_opportunities
            && self
                .blocked_clued_cards
                .saturating_sub(other.blocked_clued_cards)
                <= self
                    .secured_future_plays
                    .saturating_sub(other.secured_future_plays)
    }

    /// Unknown successors can break a genuine progress tie, but cannot buy
    /// away a token needed for a save, repair, or the follow-up clue itself.
    pub(super) fn conditional_continuation_preference(self, other: Self) -> Option<bool> {
        let demand = self.clue_demand.max(other.clue_demand);
        if self.clues < demand
            || other.clues < demand
            || self.conditional_successors == other.conditional_successors
        {
            return None;
        }
        let mut left = self.without_speculative_finesse();
        let mut right = other.without_speculative_finesse();
        left.clues = 0;
        right.clues = 0;
        left.clue_demand = 0;
        right.clue_demand = 0;
        (left == right).then_some(self.conditional_successors > other.conditional_successors)
    }

    pub(crate) fn dominates(self, other: Self) -> bool {
        let (self_value, other) = (
            self.without_speculative_finesse(),
            other.without_speculative_finesse(),
        );
        self_value.dominates_resources(other)
    }

    /// Equal-cost clues with equal realized progress should prefer more
    /// newly secured cards over the readiness of already secured cards.
    /// The caller verifies elapsed time and the actual clue bill.
    pub(super) fn clue_efficiency_preference(self, other: Self) -> bool {
        if self.score != other.score
            || self.clues != other.clues
            || self.secured_future_plays <= other.secured_future_plays
            || self.clue_demand > other.clue_demand
        {
            return false;
        }
        let normalize = |mut value: Self| {
            value.committed_future_plays = 0;
            value.visible_successors = 0;
            value
        };
        normalize(self).dominates(normalize(other))
    }

    pub(super) fn dominates_resources(self, other: Self) -> bool {
        self != other
            && other.exposed_chop_quality.no_worse_than(self.exposed_chop_quality)
            && self.foregone_blind_plays <= other.foregone_blind_plays
            && self.conditional_prompt_chains >= other.conditional_prompt_chains
            && self.score >= other.score
            && self.clues >= other.clues
            && self.score.saturating_add(self.identified_future_plays)
                >= other.score.saturating_add(other.identified_future_plays)
            && self.exposed_critical_chops <= other.exposed_critical_chops
            && self.exposed_bottom_deck_chops <= other.exposed_bottom_deck_chops
            && self.blocked_clued_cards <= other.blocked_clued_cards
            && self.score.saturating_add(self.secured_future_plays)
                >= other.score.saturating_add(other.secured_future_plays)
            && self.score.saturating_add(self.committed_future_plays)
                >= other.score.saturating_add(other.committed_future_plays)
            // Rank/distance preferences compare equal amounts of present
            // and future progress. They must not forbid converting a secured
            // card into a stack point or obtaining additional future plays.
            && (self.score != other.score
                || self.secured_future_plays != other.secured_future_plays
                || self.committed_future_plays != other.committed_future_plays
                || self.secured_card_quality.no_worse_than(other.secured_card_quality))
            && self.protected_bottom_deck_risks >= other.protected_bottom_deck_risks
            && self.visible_successors >= other.visible_successors
            && self.save_pressure <= other.save_pressure
            && self.foregone_touch_opportunities <= other.foregone_touch_opportunities
    }
}
