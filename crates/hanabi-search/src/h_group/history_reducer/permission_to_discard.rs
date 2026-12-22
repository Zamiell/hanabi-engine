//! Permission to Discard: what an Early Game play or discard tells the
//! next player about their chop.

use hanabi_core::{Card, CardId, Clue, ObservedEvent, PlayerId, PlayerView, Rank};

use super::ReplayReducer;
use crate::{
    HGroupProfile, IdentitySet,
    h_group::{
        hand::chop,
        identity::{is_playable_at, is_trash_at},
        journal::push_signal,
        move_kind::HGroupMoveKind,
        rules::{HGroupRuleId, rule_enabled},
        turn_context::HistoricalView,
        was_clued_before,
    },
};

impl ReplayReducer {
    /// How many of `player`'s cards have a positive rank-1 clue.
    fn clued_ones(&self, player: PlayerId) -> usize {
        self.hands[player.index()]
            .iter()
            .filter(|card| self.facts[card.index()].has_positive_clue(Clue::Rank(Rank::One)))
            .count()
    }

    /// Permission to Discard: in the Early Game, a player who plays or
    /// discards without cluing tells the next player that they see no Play
    /// Clue, Save Clue, or required 5 Stall for that next player to give.
    /// The next player may then discard, so the actor would have protected
    /// their chop if it held a card worth a Play or Save Clue: a playable
    /// card a clue could touch without breaking Good Touch, a 5, a critical
    /// card, or a 2 with no other copy visible to the actor. The chop is read
    /// after the action's own effects, such as an Order Chop Move. When the
    /// actor sees a clue the next player must give, that player will not
    /// discard anyway, and nothing follows about their chop.
    ///
    /// Sources:
    /// - <https://hanabi.github.io/level-9/#permission-to-discard-ptd>
    /// - <https://hanabi.github.io/level-9/#extinguishing-every-clue>
    /// - User review of p4v0s1 #19 and p4v0s9 #5 (2026-12-11)
    pub(super) fn apply_permission_to_discard(
        &mut self,
        view: &PlayerView,
        entry_index: usize,
        actor: PlayerId,
    ) {
        let entry = &view.history[entry_index];
        let observer = view.observer;
        let active_invisible = self.active_invisible();
        let gotten = self.cards.protected_with(&active_invisible);
        let Some(chop_card) = chop(&self.hands[observer.index()], &gotten) else {
            return;
        };
        // Extinguishing every clue excludes cards an upcoming player holding
        // two or more clued 1s will almost certainly Order Chop Move.
        if self.clued_ones(observer) >= 2 {
            return;
        }
        let historical = HistoricalView::new(view, entry.turn + 1);
        let (discarded, five_stalled) = self.losses_and_five_clue(&view.history[..=entry_index]);
        let stacks = self.stack_heights;
        // Hands both the actor and the observer can see.
        let shared = |player: usize| player != actor.index() && player != observer.index();
        let face = |card: CardId| historical.identity(card);
        let gotten_copy = |identity: Card, except: CardId| {
            gotten.iter().any(|card| {
                *card != except
                    && historical.identity(*card).map_or_else(
                        || self.signals.facts().known_identity(*card) == Some(identity),
                        |known| known == identity,
                    )
            })
        };
        let useful = |identity: Card| !is_trash_at(stacks, identity);
        let needs_save = |identity: Card| {
            let rank = identity.rank.number();
            useful(identity)
                && (rank == 5
                    || discarded[identity.index()] + 1 >= identity.rank.copies()
                    || (rank == 2
                        && !self.hands.iter().enumerate().any(|(player, hand)| {
                            shared(player)
                                && hand.iter().any(|card| face(*card) == Some(identity))
                                && chop(hand, &gotten)
                                    .is_none_or(|chop| face(chop) != Some(identity))
                        })))
        };
        let playable = |identity: Card| is_playable_at(stacks, identity);
        // A clue to `hand` that touches only new useful cards, no duplicate.
        let clean = |hand: &[CardId], clue: Clue| {
            let touched = hand
                .iter()
                .filter(|card| face(**card).is_some_and(|identity| clue.matches(identity)))
                .collect::<Vec<_>>();
            touched.iter().enumerate().all(|(index, card)| {
                gotten.contains(card)
                    || face(**card).is_some_and(|identity| {
                        useful(identity)
                            && !gotten_copy(identity, **card)
                            && !touched[..index]
                                .iter()
                                .any(|other| historical.identity(**other) == Some(identity))
                    })
            })
        };
        // In a modelled perspective a hand the actor saw may be unknown here;
        // an unseen card could have been the clue the actor left.
        if self
            .hands
            .iter()
            .enumerate()
            .any(|(player, hand)| shared(player) && hand.iter().any(|card| face(*card).is_none()))
        {
            return;
        }
        let clue_to_give = self.hands.iter().enumerate().any(|(player, hand)| {
            shared(player)
                && (chop(hand, &gotten).and_then(face).is_some_and(needs_save)
                    || hand.iter().any(|card| {
                        !gotten.contains(card)
                            && face(*card).is_some_and(|known| {
                                (playable(known) || (!five_stalled && known.rank == Rank::Five))
                                    && [Clue::Suit(known.suit), Clue::Rank(known.rank)]
                                        .into_iter()
                                        .any(|clue| clean(hand, clue))
                            })
                    }))
        });
        if clue_to_give {
            return;
        }
        let excluded = IdentitySet::all()
            .iter()
            .filter(|identity| {
                (playable(*identity) && !gotten_copy(*identity, chop_card)) || needs_save(*identity)
            })
            .collect::<Vec<_>>();
        for identity in excluded {
            push_signal(
                &mut self.signals,
                entry,
                actor,
                Some(observer),
                HGroupMoveKind::PermissionToDiscard,
                vec![chop_card],
                Some(identity),
            );
        }
    }

    /// The actor and their previous player when this entry is an Early Game
    /// play or discard that grants the observer Permission to Discard.
    pub(super) fn permission_to_discard_actor(
        &self,
        view: &PlayerView,
        profile: HGroupProfile,
        entry_index: usize,
    ) -> Option<(PlayerId, PlayerId)> {
        let entry = &view.history[entry_index];
        let (actor, played) = match &entry.event {
            ObservedEvent::Played { player, card, .. } => (*player, Some(*card)),
            ObservedEvent::Discarded { player, .. } => (*player, None),
            _ => return None,
        };
        let player_count = self.hands.len();
        let previous = actor.previous_player(player_count);
        let guided = played.is_some_and(|card| {
            rule_enabled(profile, HGroupRuleId::Bluffs)
                && !was_clued_before(view, entry.turn, card)
                && self.signals.iter().any(|signal| {
                    signal.turn < entry.turn
                        && signal.cards.contains(&card)
                        && crate::h_group::decision::guided_blind_play(signal.kind)
                })
        });
        (self.early_game
            && rule_enabled(profile, HGroupRuleId::Stalling)
            && self.historical_clue_tokens > 0
            && view.observer == actor.next_player(player_count)
            && !guided)
            .then_some((actor, previous))
    }
}
