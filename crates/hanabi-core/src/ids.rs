use core::fmt;

/// A stable identifier for a physical card.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CardId(usize);

impl CardId {
    #[must_use]
    pub const fn new(index: usize) -> Self {
        Self(index)
    }

    #[must_use]
    pub const fn index(self) -> usize {
        self.0
    }
}

impl fmt::Display for CardId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "#{}", self.0)
    }
}

/// A zero-based player identifier.
///
/// The seat helpers take the table's player count as `players` and work modulo
/// it, in turn order.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PlayerId(u8);

impl PlayerId {
    #[must_use]
    pub const fn new(index: u8) -> Self {
        Self(index)
    }

    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// The player seated at `index`.
    ///
    /// # Panics
    ///
    /// Panics if `index` does not fit a seat number.
    #[must_use]
    pub fn from_index(index: usize) -> Self {
        Self(u8::try_from(index).expect("a seat index fits in u8"))
    }

    /// Seats from `self` forward to `to` in turn order, in `0..players`:
    /// 0 for the same player, 1 for the next player.
    #[must_use]
    pub const fn seat_distance(self, to: Self, players: usize) -> usize {
        (to.index() + players - self.index()) % players
    }

    /// The player `distance` seats after `self` in turn order.
    ///
    /// # Panics
    ///
    /// Panics if `players` is zero.
    #[must_use]
    pub fn seat_after(self, distance: usize, players: usize) -> Self {
        Self::from_index((self.index() + distance) % players)
    }

    /// The player who moves immediately after `self`.
    ///
    /// # Panics
    ///
    /// Panics if `players` is zero.
    #[must_use]
    pub fn next_player(self, players: usize) -> Self {
        self.seat_after(1, players)
    }

    /// The player who moved immediately before `self`.
    ///
    /// # Panics
    ///
    /// Panics if `players` is zero.
    #[must_use]
    pub fn previous_player(self, players: usize) -> Self {
        self.seat_after(players - 1, players)
    }

    /// Every other player in turn order, starting with the one after `self`.
    pub fn players_after(self, players: usize) -> impl DoubleEndedIterator<Item = Self> + Clone {
        (1..players).map(move |distance| self.seat_after(distance, players))
    }

    /// Turns from `self`'s turn until `to` next moves: [`Self::seat_distance`],
    /// except that `to == self` waits a full round (`players`), not zero.
    #[must_use]
    pub const fn turns_until(self, to: Self, players: usize) -> usize {
        match self.seat_distance(to, players) {
            0 => players,
            distance => distance,
        }
    }
}

impl fmt::Display for PlayerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "P{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seat_helpers_wrap_in_turn_order() {
        let [alice, bob, cathy, donald] = [0, 1, 2, 3].map(PlayerId::new);
        assert_eq!(donald.seat_distance(bob, 4), 2);
        assert_eq!(bob.seat_distance(bob, 4), 0);
        assert_eq!(cathy.seat_after(3, 4), bob);
        assert_eq!(donald.next_player(4), alice);
        assert_eq!(alice.previous_player(4), donald);
        assert_eq!(
            cathy.players_after(4).collect::<Vec<_>>(),
            [donald, alice, bob]
        );
        assert_eq!(bob.turns_until(cathy, 4), 1);
        assert_eq!(bob.turns_until(bob, 4), 4);
    }
}
