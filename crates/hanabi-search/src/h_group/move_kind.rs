//! Semantic move families recognized by the H-Group interpreter.

/// Semantic families used by the cumulative H-Group interpreter.
///
/// The documentation gives many combinations their own names. The engine
/// represents combinations as a sequence of these primitive effects instead
/// of duplicating state-transition code for every name. For example, a Trash
/// Push Finesse is represented by `TrashPush` followed by `Finesse`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[non_exhaustive]
pub enum HGroupMoveKind {
    /// [Play Clues](https://hanabi.github.io/beginner/play-clues/)
    PlayClue,
    /// [Save Clues](https://hanabi.github.io/beginner/save-clues/)
    SaveClue,
    /// [5 Stall](https://hanabi.github.io/level-2/#the-5-stall-cluing-off-chop-5s)
    FiveStall,
    /// [Prompt](https://hanabi.github.io/level-1/#the-prompt)
    Prompt,
    /// [Finesse](https://hanabi.github.io/level-1/#the-finesse)
    Finesse,
    /// [Reverse Finesse](https://hanabi.github.io/level-2/#the-reverse-finesse)
    ReverseFinesse,
    /// [Self-Finesse](https://hanabi.github.io/level-2/#the-self-finesse)
    SelfFinesse,
    /// [Layered Finesse](https://hanabi.github.io/level-5/#the-layered-finesse)
    LayeredFinesse,
    /// [Hidden Finesse](https://hanabi.github.io/level-5/#the-hidden-finesse)
    HiddenFinesse,
    /// [Clandestine Finesse](https://hanabi.github.io/level-5/#the-clandestine-finesse)
    ClandestineFinesse,
    /// [Queued Finesse](https://hanabi.github.io/level-5/#the-queued-finesse)
    QueuedFinesse,
    /// [Ambiguous Finesse](https://hanabi.github.io/level-5/#the-ambiguous-finesse)
    AmbiguousFinesse,
    /// [Fix Clue](https://hanabi.github.io/level-3/#the-fix-clue)
    FixClue,
    /// [Sarcastic Discard](https://hanabi.github.io/level-3/#the-sarcastic-discard-sd)
    SarcasticDiscard,
    /// [Chop Moves](https://hanabi.github.io/level-4/#chop-moves)
    ChopMove,
    /// [Order Chop Move](https://hanabi.github.io/level-4/#the-order-chop-move-ocm)
    OrderChopMove,
    /// [Trash Chop Move](https://hanabi.github.io/level-4/#the-trash-chop-move-tcm)
    TrashChopMove,
    /// [5's Chop Move](https://hanabi.github.io/level-4/#the-5s-chop-move-5cm)
    FiveChopMove,
    /// [Tempo Clue](https://hanabi.github.io/level-6/#the-tempo-clue)
    TempoClue,
    /// [Tempo Clue Chop Move](https://hanabi.github.io/level-6/#the-tempo-clue-chop-move-tccm)
    TempoClueChopMove,
    /// [Scream Discard Chop Move](https://hanabi.github.io/level-7/#the-scream-discard-chop-move-sdcm)
    ScreamDiscard,
    /// [Shout Discard Chop Move](https://hanabi.github.io/level-7/#the-shout-discard-chop-move)
    ShoutDiscard,
    /// [Generation Discard](https://hanabi.github.io/level-7/#the-generation-discard)
    GenerationDiscard,
    /// [Positional Discard](https://hanabi.github.io/level-8/#the-positional-discard-indicating-a-play-with-a-discard)
    PositionalDiscard,
    /// [Positional Misplay](https://hanabi.github.io/level-8/#the-positional-misplay-indicating-a-play-with-a-misplay)
    PositionalMisplay,
    /// [Double Positional Misplay](https://hanabi.github.io/level-8/#the-double-positional-misplay-indicating-two-plays-with-a-misplay)
    DoublePositionalMisplay,
    /// [Distribution Clue](https://hanabi.github.io/level-8/#the-distribution-clue)
    DistributionClue,
    /// [Stalling Situations](https://hanabi.github.io/level-9/#stalling-situations)
    Stall,
    /// [Early Game Stall](https://hanabi.github.io/level-9/#the-early-game-severity-1-stalling)
    EarlyGameStall,
    /// [Double Discard Avoidance](https://hanabi.github.io/level-9/#double-discard-situations--double-discard-avoidance-dda-severity-2-stalling)
    DoubleDiscardAvoidance,
    /// [Locked Hand Save](https://hanabi.github.io/level-9/#the-locked-hand-save-lhs)
    LockedHandSave,
    /// [Fill-In Clue](https://hanabi.github.io/level-9/#the-fill-in-clue)
    FillInClue,
    /// [Anxiety Play](https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play)
    AnxietyPlay,
    /// [8 Clue Save](https://hanabi.github.io/level-9/#the-8-clue-save-8cs)
    EightClueSave,
    /// [Burn](https://hanabi.github.io/level-8/#burning-end-game-stalling)
    Burn,
    /// [Gentleman's and Baton Discards](https://hanabi.github.io/level-10/#the-gentlemans-discard-gd)
    TransferDiscard,
    /// [Gentleman's Discard](https://hanabi.github.io/level-10/#the-gentlemans-discard-gd)
    GentlemansDiscard,
    /// [Layered Gentleman's Discard](https://hanabi.github.io/level-10/#the-layered-gentlemans-discard)
    LayeredGentlemansDiscard,
    /// [Baton Discard](https://hanabi.github.io/level-10/#the-baton-discard-bd)
    BatonDiscard,
    /// [Sarcastic Finesse](https://hanabi.github.io/level-10/#the-sarcastic-finesse)
    SarcasticFinesse,
    /// [Certain Finesse](https://hanabi.github.io/level-10/#the-certain-finesse--the-certain-discard)
    CertainFinesse,
    /// [Certain Discard](https://hanabi.github.io/level-10/#the-certain-finesse--the-certain-discard)
    CertainDiscard,
    /// [Composition Finesse](https://hanabi.github.io/level-10/#the-composition-finesse)
    CompositionFinesse,
    /// [Clarity Principle](https://hanabi.github.io/level-6/#clarity-principle-part-1)
    Clarity,
    /// [Bluff](https://hanabi.github.io/level-11/#the-bluff)
    Bluff,
    /// [Self-Bluff](https://hanabi.github.io/level-11/#the-self-bluff)
    SelfBluff,
    /// [3 Bluff](https://hanabi.github.io/level-13/#the-3-bluff)
    ThreeBluff,
    /// [Critical Color Bluff](https://hanabi.github.io/level-13/#the-critical-color-bluff-ccb)
    CriticalColorBluff,
    /// [Hard Bluff](https://hanabi.github.io/level-13/#the-hard-bluff)
    HardBluff,
    /// [Good Touch Bluff](https://hanabi.github.io/level-13/#the-good-touch-bluff)
    GoodTouchBluff,
    /// [Double Bluff](https://hanabi.github.io/level-15/#the-double-bluff)
    DoubleBluff,
    /// [Hard Double Bluff](https://hanabi.github.io/level-15/#the-hard-double-bluff)
    HardDoubleBluff,
    /// [Pestilent Double Bluff](https://hanabi.github.io/level-15/#the-pestilent-double-bluff-pdb)
    PestilentDoubleBluff,
    /// [Selfish Clue](https://hanabi.github.io/level-12/#the-selfish-clue)
    SelfishClue,
    /// [Selfish Finesse](https://hanabi.github.io/level-12/#the-selfish-finesse-a-finesse-through-your-own-hand)
    SelfishFinesse,
    /// [Stale 1's Clue](https://hanabi.github.io/level-12/#the-stale-1s-clue)
    StaleOnesClue,
    /// [Focus Inversion](https://hanabi.github.io/level-12/#focus-inversion)
    FocusInversion,
    /// [Context](https://hanabi.github.io/level-12/#context)
    Context,
    /// [Trash Push](https://hanabi.github.io/level-14/#the-trash-push)
    TrashPush,
    /// [Trash Push Prompt](https://hanabi.github.io/level-14/#the-trash-push-prompt--the-trash-push-finesse)
    TrashPushPrompt,
    /// [Trash Push Finesse](https://hanabi.github.io/level-14/#the-trash-push-prompt--the-trash-push-finesse)
    TrashPushFinesse,
    /// [Trash Finesse](https://hanabi.github.io/level-14/#the-trash-finesse)
    TrashFinesse,
    /// [Reverse Trash Finesse](https://hanabi.github.io/level-14/#the-reverse-trash-finesse)
    ReverseTrashFinesse,
    /// [Forced Gentleman's Discard Chop Move](https://hanabi.github.io/level-14/#the-forced-gentlemans-discard-chop-move)
    ForcedGentlemansDiscardChopMove,
    /// [Trash Bluff](https://hanabi.github.io/level-14/#the-trash-bluff)
    TrashBluff,
    /// [Trash Order Chop Move](https://hanabi.github.io/level-14/#the-trash-order-chop-move-tocm)
    TrashOrderChopMove,
    /// [Ejections](https://hanabi.github.io/level-16/#ejections)
    Ejection,
    /// [Discharges](https://hanabi.github.io/level-16/#discharges)
    Discharge,
    /// [5 Color Ejection](https://hanabi.github.io/level-16/#the-5-color-ejection-5ce)
    FiveColorEjection,
    /// [Unknown Trash Discharge](https://hanabi.github.io/level-16/#the-unknown-trash-discharge-1-for-1-form-utd)
    UnknownTrashDischarge,
    /// [Unknown Dupe Discharge](https://hanabi.github.io/level-16/#the-unknown-dupe-discharge-udd)
    UnknownDupeDischarge,
    /// [Dupe Tech](https://hanabi.github.io/level-17/#the-duplicitous-value-clue)
    Duplication,
    /// [Duplicitous Value Clue](https://hanabi.github.io/level-17/#the-duplicitous-value-clue)
    DuplicitousValue,
    /// [Duplicitous Blind-Play](https://hanabi.github.io/level-17/#the-duplicitous-blind-play)
    DuplicitousBlindPlay,
    /// [Duplicitous Tempo Clue](https://hanabi.github.io/level-17/#the-duplicitous-tempo-clue)
    DuplicitousTempo,
    /// [Assisted Trash Chop Move](https://hanabi.github.io/level-17/#the-assisted-trash-chop-move)
    AssistedTrashChopMove,
    /// [Time Travel Chop Move](https://hanabi.github.io/level-17/#the-time-travel-chop-move-direct-form)
    TimeTravelChopMove,
    /// [Elimination](https://hanabi.github.io/level-18/#elimination--elimination-notes)
    Elimination,
    /// [Elimination Finesse](https://hanabi.github.io/level-18/#the-elimination-finesse)
    EliminationFinesse,
    /// [Elimination Blind-Play](https://hanabi.github.io/level-18/#the-elimination-blind-play)
    EliminationBlindPlay,
    /// [Elimination Play Clue](https://hanabi.github.io/level-18/#the-elimination-play-clue)
    EliminationPlayClue,
    /// [Elimination Riding Deduction](https://hanabi.github.io/level-18/#the-elimination-riding-deduction)
    EliminationRiding,
    /// [Elimination Self-Chop Move](https://hanabi.github.io/level-18/#the-elimination-self-chop-move)
    EliminationSelfChopMove,
    /// [Trash Touch Elimination](https://hanabi.github.io/level-18/#trash-touch-elimination-tte)
    TrashTouchElimination,
    /// [5 Pull](https://hanabi.github.io/level-19/#the-5-pull)
    FivePull,
    /// [5 Number Ejection](https://hanabi.github.io/level-19/#the-5-number-ejection-5ne)
    FiveNumberEjection,
    /// [5 Number Discharge](https://hanabi.github.io/level-19/#the-5-number-discharge-5nd)
    FiveNumberDischarge,
    /// [Occupied Play Clue and Occupied Finesse](https://hanabi.github.io/level-20/#the-occupied-play-clue--the-occupied-finesse-opc)
    OccupiedPlay,
    /// [Out-of-Order Play Clue](https://hanabi.github.io/level-20/#the-out-of-order-play-clue-triple-o--ooo)
    OutOfOrderPlay,
    /// [Out-of-Order Finesse](https://hanabi.github.io/level-20/#the-out-of-order-finesse)
    OutOfOrderFinesse,
    /// [Suboptimal Prompt/Finesse/Bluff](https://hanabi.github.io/level-20/#the-suboptimal-prompt--the-suboptimal-finesse--the-suboptimal-bluff)
    SuboptimalConnection,
    /// [No-Information Finesse](https://hanabi.github.io/level-20/#the-no-information-finesse)
    NoInformationFinesse,
    /// [No-Information Double Bluff](https://hanabi.github.io/level-20/#the-no-information-double-bluff-nidb)
    NoInformationDoubleBluff,
    /// [Ignition](https://hanabi.github.io/level-21/#ignition)
    Ignition,
    /// [Replay Double Ignition](https://hanabi.github.io/level-21/#the-replay-double-ignition-rdi)
    ReplayDoubleIgnition,
    /// [Trash Double Ignition](https://hanabi.github.io/level-21/#the-trash-double-ignition-tdi)
    TrashDoubleIgnition,
    /// [Poke Double Ignition](https://hanabi.github.io/level-21/#the-poke-double-ignition-pdi)
    PokeDoubleIgnition,
    /// [Chop Move Ignition](https://hanabi.github.io/level-21/#the-chop-move-ignition-cmi-with-1-card-chop-moved)
    ChopMoveIgnition,
    /// [Bomb Double Ignition](https://hanabi.github.io/level-21/#bomb-double-ignition)
    BombDoubleIgnition,
    /// [Bomb Triple Ignition](https://hanabi.github.io/level-21/#bomb-triple-ignition)
    BombTripleIgnition,
    /// [Phantom Playable Cards](https://hanabi.github.io/level-22/#phantom-playable-cards)
    PhantomPlayable,
    /// [Sacrifice Discard](https://hanabi.github.io/level-22/#the-sacrifice-discard)
    SacrificeDiscard,
    /// [Echo Scream Discard Chop Move](https://hanabi.github.io/level-22/#the-echo-scream-discard-chop-move-esdcm)
    EchoScreamDiscard,
    /// [Composition Discard](https://hanabi.github.io/level-22/#the-composition-discard)
    CompositionDiscard,
    /// [Rebellious Discard](https://hanabi.github.io/level-22/#the-rebellious-discard)
    RebelliousDiscard,
    /// [Charms](https://hanabi.github.io/level-23/#charms)
    Charm,
    /// [Blaze Discard](https://hanabi.github.io/level-23/#the-blaze-discard)
    BlazeDiscard,
    /// [Hesitation Blind-Play](https://hanabi.github.io/level-23/#the-hesitation-blind-play)
    HesitationBlindPlay,
    /// [Unnecessary Moves](https://hanabi.github.io/level-24/#unnecessary-moves)
    UnnecessaryMove,
    /// [Unnecessary move with known trash](https://hanabi.github.io/level-24/#unnecessary-moves-with-known-trash--ignition)
    UnnecessaryIgnition,
    /// [Unnecessary move with unknown trash off chop](https://hanabi.github.io/level-24/#unnecessary-moves-with-unknown-trash-off-chop--chop-move)
    UnnecessaryChopMove,
    /// [Unnecessary move with unknown trash on chop](https://hanabi.github.io/level-24/#unnecessary-moves-with-unknown-trash-on-chop--trash-push)
    UnnecessaryTrashPush,
    /// [Priority](https://hanabi.github.io/level-25/#the-priority-prompt--the-priority-finesse)
    Priority,
    /// [Max-level extras](https://hanabi.github.io/extras/)
    Extra,
    /// [Transfer Chop Move](https://hanabi.github.io/extras/chop-moves/#the-transfer-chop-move)
    TransferChopMove,
    /// [Misplay Chop Move](https://hanabi.github.io/extras/chop-moves/#the-misplay-chop-move)
    MisplayChopMove,
    /// [Double Order Chop Move](https://hanabi.github.io/extras/chop-moves/#double-order-chop-move-for-3-player-games)
    DoubleOrderChopMove,
    /// [Spillover Chop Move](https://hanabi.github.io/extras/chop-moves/#spillover-chop-move)
    SpilloverChopMove,
    /// [Negative Self-Chop Move](https://hanabi.github.io/extras/chop-moves/#the-negative-self-chop-move)
    NegativeSelfChopMove,
    /// [Out-of-Position Ejection](https://hanabi.github.io/extras/ejection-extensions/#the-out-of-position-ejection)
    OutOfPositionEjection,
    /// [Stacked Ejection](https://hanabi.github.io/extras/ejection-extensions/#the-stacked-ejection)
    StackedEjection,
    /// [Double Ejection](https://hanabi.github.io/extras/ejection-extensions/#the-double-ejection)
    DoubleEjection,
    /// [Promise Clue](https://hanabi.github.io/extras/discards-misplays/#the-promise-clue--the-promise-discard)
    PromiseClue,
    /// [Promise Discard](https://hanabi.github.io/extras/discards-misplays/#the-promise-clue--the-promise-discard)
    PromiseDiscard,
    /// [Trash Push Discharge](https://hanabi.github.io/extras/discharges/#the-trash-push-discharge-tpd)
    TrashPushDischarge,
    /// [Trash Push Ejection](https://hanabi.github.io/extras/ejections/#trash-push-ejection)
    TrashPushEjection,
    /// [Bad Chop Move Ejection](https://hanabi.github.io/extras/ejections/#the-bad-chop-move-ejection-bcme)
    BadChopMoveEjection,
    /// [Rank Choice Ejection](https://hanabi.github.io/extras/ejections/#the-rank-choice-ejection-with-a-number-2-or-a-number-5-rce)
    RankChoiceEjection,
    /// [Trash Ejection](https://hanabi.github.io/extras/ejections/#the-trash-ejection)
    TrashEjection,
    /// [Replay Ejection](https://hanabi.github.io/extras/ejections/#the-replay-ejection)
    ReplayEjection,
    /// [Poke Ejection](https://hanabi.github.io/extras/ejections/#the-poke-ejection)
    PokeEjection,
    /// [Cautious Generation Discard](https://hanabi.github.io/extras/discards-misplays/#the-cautious-generation-discard)
    CautiousGenerationDiscard,
    /// [Unknown Trash Charm](https://hanabi.github.io/extras/charms/#the-unknown-trash-charm-utc)
    UnknownTrashCharm,
    /// [Junk Charm](https://hanabi.github.io/extras/charms/#the-junk-charm-for-1s)
    JunkCharm,
    /// [Out-of-Position Discharge/Charm](https://hanabi.github.io/extras/ejection-extensions/#the-out-of-position-dischargecharm)
    OutOfPositionDischarge,
    /// [Stacked Discharge/Charm](https://hanabi.github.io/extras/ejection-extensions/#the-stacked-dischargecharm)
    StackedDischarge,
    /// [Bad Trash Finesse Ejection](https://hanabi.github.io/extras/ejections/#the-bad-trash-finesse-ejection--the-bad-trash-bluff-ejection)
    BadTrashFinesseEjection,
    /// [Trash Finesse Push Ejection](https://hanabi.github.io/extras/ejections/#the-trash-finesse-push-ejection--the-trash-bluff-push-ejection)
    TrashFinessePushEjection,
    /// [Just-In-Time Fix Clue](https://hanabi.github.io/extras/fix-clues/#the-just-in-time-fix-clue-jit)
    JustInTimeFix,
    /// [Elimination Rewrite](https://hanabi.github.io/extras/miscellaneous/#the-elimination-rewrite-for-1s)
    EliminationRewrite,
    /// [Negative Blind-Play](https://hanabi.github.io/extras/miscellaneous/#the-negative-blind-play)
    NegativeBlindPlay,
    /// [Continuation Clue](https://hanabi.github.io/extras/play-clues/#the-continuation-clue-touching-both-inside-and-outside-a-layer)
    ContinuationClue,
    /// [Trash Pull](https://hanabi.github.io/extras/pushes-pulls/#the-trash-pull)
    TrashPull,
    /// [Fake Save](https://hanabi.github.io/extras/save-clues/#the-fake-save)
    FakeSave,
    /// [Saving Playable Cards when Preceding Cards Are Not Promptable](https://hanabi.github.io/extras/save-clues/#saving-playable-cards-when-the-preceding-cards-are-not-promptable)
    UnpromptablePredecessorSave,
    /// [Self Color Bluff](https://hanabi.github.io/extras/special-bluffs/#self-color-bluffs-1-for-1-form-scb)
    SelfColorBluff,
    /// [Self Color Double Bluff](https://hanabi.github.io/extras/special-bluffs/#self-color-double-bluff-scdb)
    SelfColorDoubleBluff,
    /// [Elimination Bluff](https://hanabi.github.io/extras/special-bluffs/#the-elimination-bluff--the-elimination-layered-finesse)
    EliminationBluff,
    /// [Known Priority Bluff](https://hanabi.github.io/extras/special-bluffs/#the-known-priority-bluff)
    KnownPriorityBluff,
    /// [Pestilent Triple Bluff](https://hanabi.github.io/extras/special-bluffs/#the-pestilent-triple-bluff)
    PestilentTripleBluff,
    /// [Pass Bluff](https://hanabi.github.io/extras/special-bluffs/#the-pass-bluff)
    PassBluff,
    /// [Purge Bluff](https://hanabi.github.io/extras/special-bluffs/#the-purge-bluff-layered-bluff)
    PurgeBluff,
    /// [Ambiguous Finesse Pass-Back](https://hanabi.github.io/extras/special-finesses/#the-ambiguous-finesse-pass-back-afpb)
    AmbiguousFinessePassBack,
    /// [Certain Priority Finesse](https://hanabi.github.io/extras/special-finesses/#potential-priority-duplication--the-certain-priority-finesse-or-priority-certain-finesse)
    CertainPriorityFinesse,
    /// [Patch Finesse](https://hanabi.github.io/extras/special-finesses/#the-patch-finesse)
    PatchFinesse,
    /// [Surreptitious Finesse](https://hanabi.github.io/extras/special-finesses/#the-surreptitious-finesse)
    SurreptitiousFinesse,
    /// [Inverted Priority Finesse](https://hanabi.github.io/extras/special-finesses/#inverted-priority-finesse)
    InvertedPriorityFinesse,
    /// [Finesse with a Lie Component](https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component)
    LieComponentFinesse,
    /// [Declined 5's Finesse](https://hanabi.github.io/extras/special-finesses/#the-declined-5s-finesse)
    DeclinedFiveFinesse,
    /// [Rank Choice Save Finesse/Bluff](https://hanabi.github.io/extras/special-finesses/#the-rank-choice-save-finesse--the-rank-choice-save-bluff)
    RankChoiceSaveFinesse,
    /// An earlier provisional signal was publicly disproved. This is audit
    /// metadata, not a playable convention level.
    Retraction,
    /// A Bluff's target took another action instead of the immediate
    /// blind-play, so the Bluff never happened: its identity claim is
    /// withdrawn without excluding that identity
    /// ([Lie Principle](https://hanabi.github.io/level-11/#lie-principle)).
    /// Audit metadata, not a playable convention level.
    UnrevealedBluff,
    /// In the Early Game, a player who plays or discards instead of cluing
    /// has extinguished every Play and Save Clue outside the previous
    /// player's hand. The observer's chop therefore excludes this identity
    /// ([Permission to Discard](https://hanabi.github.io/level-9/#permission-to-discard-ptd)).
    /// Audit metadata, not a playable convention level.
    PermissionToDiscard,
}

impl HGroupMoveKind {
    /// Every move kind, in declaration order.
    pub const ALL: [Self; 163] = [
        Self::PlayClue,
        Self::SaveClue,
        Self::FiveStall,
        Self::Prompt,
        Self::Finesse,
        Self::ReverseFinesse,
        Self::SelfFinesse,
        Self::LayeredFinesse,
        Self::HiddenFinesse,
        Self::ClandestineFinesse,
        Self::QueuedFinesse,
        Self::AmbiguousFinesse,
        Self::FixClue,
        Self::SarcasticDiscard,
        Self::ChopMove,
        Self::OrderChopMove,
        Self::TrashChopMove,
        Self::FiveChopMove,
        Self::TempoClue,
        Self::TempoClueChopMove,
        Self::ScreamDiscard,
        Self::ShoutDiscard,
        Self::GenerationDiscard,
        Self::PositionalDiscard,
        Self::PositionalMisplay,
        Self::DoublePositionalMisplay,
        Self::DistributionClue,
        Self::Stall,
        Self::EarlyGameStall,
        Self::DoubleDiscardAvoidance,
        Self::LockedHandSave,
        Self::FillInClue,
        Self::AnxietyPlay,
        Self::EightClueSave,
        Self::Burn,
        Self::TransferDiscard,
        Self::GentlemansDiscard,
        Self::LayeredGentlemansDiscard,
        Self::BatonDiscard,
        Self::SarcasticFinesse,
        Self::CertainFinesse,
        Self::CertainDiscard,
        Self::CompositionFinesse,
        Self::Clarity,
        Self::Bluff,
        Self::SelfBluff,
        Self::ThreeBluff,
        Self::CriticalColorBluff,
        Self::HardBluff,
        Self::GoodTouchBluff,
        Self::DoubleBluff,
        Self::HardDoubleBluff,
        Self::PestilentDoubleBluff,
        Self::SelfishClue,
        Self::SelfishFinesse,
        Self::StaleOnesClue,
        Self::FocusInversion,
        Self::Context,
        Self::TrashPush,
        Self::TrashPushPrompt,
        Self::TrashPushFinesse,
        Self::TrashFinesse,
        Self::ReverseTrashFinesse,
        Self::ForcedGentlemansDiscardChopMove,
        Self::TrashBluff,
        Self::TrashOrderChopMove,
        Self::Ejection,
        Self::Discharge,
        Self::FiveColorEjection,
        Self::UnknownTrashDischarge,
        Self::UnknownDupeDischarge,
        Self::Duplication,
        Self::DuplicitousValue,
        Self::DuplicitousBlindPlay,
        Self::DuplicitousTempo,
        Self::AssistedTrashChopMove,
        Self::TimeTravelChopMove,
        Self::Elimination,
        Self::EliminationFinesse,
        Self::EliminationBlindPlay,
        Self::EliminationPlayClue,
        Self::EliminationRiding,
        Self::EliminationSelfChopMove,
        Self::TrashTouchElimination,
        Self::FivePull,
        Self::FiveNumberEjection,
        Self::FiveNumberDischarge,
        Self::OccupiedPlay,
        Self::OutOfOrderPlay,
        Self::OutOfOrderFinesse,
        Self::SuboptimalConnection,
        Self::NoInformationFinesse,
        Self::NoInformationDoubleBluff,
        Self::Ignition,
        Self::ReplayDoubleIgnition,
        Self::TrashDoubleIgnition,
        Self::PokeDoubleIgnition,
        Self::ChopMoveIgnition,
        Self::BombDoubleIgnition,
        Self::BombTripleIgnition,
        Self::PhantomPlayable,
        Self::SacrificeDiscard,
        Self::EchoScreamDiscard,
        Self::CompositionDiscard,
        Self::RebelliousDiscard,
        Self::Charm,
        Self::BlazeDiscard,
        Self::HesitationBlindPlay,
        Self::UnnecessaryMove,
        Self::UnnecessaryIgnition,
        Self::UnnecessaryChopMove,
        Self::UnnecessaryTrashPush,
        Self::Priority,
        Self::Extra,
        Self::TransferChopMove,
        Self::MisplayChopMove,
        Self::DoubleOrderChopMove,
        Self::SpilloverChopMove,
        Self::NegativeSelfChopMove,
        Self::OutOfPositionEjection,
        Self::StackedEjection,
        Self::DoubleEjection,
        Self::PromiseClue,
        Self::PromiseDiscard,
        Self::TrashPushDischarge,
        Self::TrashPushEjection,
        Self::BadChopMoveEjection,
        Self::RankChoiceEjection,
        Self::TrashEjection,
        Self::ReplayEjection,
        Self::PokeEjection,
        Self::CautiousGenerationDiscard,
        Self::UnknownTrashCharm,
        Self::JunkCharm,
        Self::OutOfPositionDischarge,
        Self::StackedDischarge,
        Self::BadTrashFinesseEjection,
        Self::TrashFinessePushEjection,
        Self::JustInTimeFix,
        Self::EliminationRewrite,
        Self::NegativeBlindPlay,
        Self::ContinuationClue,
        Self::TrashPull,
        Self::FakeSave,
        Self::UnpromptablePredecessorSave,
        Self::SelfColorBluff,
        Self::SelfColorDoubleBluff,
        Self::EliminationBluff,
        Self::KnownPriorityBluff,
        Self::PestilentTripleBluff,
        Self::PassBluff,
        Self::PurgeBluff,
        Self::AmbiguousFinessePassBack,
        Self::CertainPriorityFinesse,
        Self::PatchFinesse,
        Self::SurreptitiousFinesse,
        Self::InvertedPriorityFinesse,
        Self::LieComponentFinesse,
        Self::DeclinedFiveFinesse,
        Self::RankChoiceSaveFinesse,
        Self::Retraction,
        Self::UnrevealedBluff,
        Self::PermissionToDiscard,
    ];

    /// The kind's name with spaces between words, as the explanation text
    /// prints it: `ReverseFinesse` is "Reverse Finesse".
    #[must_use]
    #[expect(clippy::too_many_lines, reason = "one arm per move kind")]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::PlayClue => "Play Clue",
            Self::SaveClue => "Save Clue",
            Self::FiveStall => "Five Stall",
            Self::Prompt => "Prompt",
            Self::Finesse => "Finesse",
            Self::ReverseFinesse => "Reverse Finesse",
            Self::SelfFinesse => "Self Finesse",
            Self::LayeredFinesse => "Layered Finesse",
            Self::HiddenFinesse => "Hidden Finesse",
            Self::ClandestineFinesse => "Clandestine Finesse",
            Self::QueuedFinesse => "Queued Finesse",
            Self::AmbiguousFinesse => "Ambiguous Finesse",
            Self::FixClue => "Fix Clue",
            Self::SarcasticDiscard => "Sarcastic Discard",
            Self::ChopMove => "Chop Move",
            Self::OrderChopMove => "Order Chop Move",
            Self::TrashChopMove => "Trash Chop Move",
            Self::FiveChopMove => "Five Chop Move",
            Self::TempoClue => "Tempo Clue",
            Self::TempoClueChopMove => "Tempo Clue Chop Move",
            Self::ScreamDiscard => "Scream Discard",
            Self::ShoutDiscard => "Shout Discard",
            Self::GenerationDiscard => "Generation Discard",
            Self::PositionalDiscard => "Positional Discard",
            Self::PositionalMisplay => "Positional Misplay",
            Self::DoublePositionalMisplay => "Double Positional Misplay",
            Self::DistributionClue => "Distribution Clue",
            Self::Stall => "Stall",
            Self::EarlyGameStall => "Early Game Stall",
            Self::DoubleDiscardAvoidance => "Double Discard Avoidance",
            Self::LockedHandSave => "Locked Hand Save",
            Self::FillInClue => "Fill In Clue",
            Self::AnxietyPlay => "Anxiety Play",
            Self::EightClueSave => "Eight Clue Save",
            Self::Burn => "Burn",
            Self::TransferDiscard => "Transfer Discard",
            Self::GentlemansDiscard => "Gentlemans Discard",
            Self::LayeredGentlemansDiscard => "Layered Gentlemans Discard",
            Self::BatonDiscard => "Baton Discard",
            Self::SarcasticFinesse => "Sarcastic Finesse",
            Self::CertainFinesse => "Certain Finesse",
            Self::CertainDiscard => "Certain Discard",
            Self::CompositionFinesse => "Composition Finesse",
            Self::Clarity => "Clarity",
            Self::Bluff => "Bluff",
            Self::SelfBluff => "Self Bluff",
            Self::ThreeBluff => "Three Bluff",
            Self::CriticalColorBluff => "Critical Color Bluff",
            Self::HardBluff => "Hard Bluff",
            Self::GoodTouchBluff => "Good Touch Bluff",
            Self::DoubleBluff => "Double Bluff",
            Self::HardDoubleBluff => "Hard Double Bluff",
            Self::PestilentDoubleBluff => "Pestilent Double Bluff",
            Self::SelfishClue => "Selfish Clue",
            Self::SelfishFinesse => "Selfish Finesse",
            Self::StaleOnesClue => "Stale Ones Clue",
            Self::FocusInversion => "Focus Inversion",
            Self::Context => "Context",
            Self::TrashPush => "Trash Push",
            Self::TrashPushPrompt => "Trash Push Prompt",
            Self::TrashPushFinesse => "Trash Push Finesse",
            Self::TrashFinesse => "Trash Finesse",
            Self::ReverseTrashFinesse => "Reverse Trash Finesse",
            Self::ForcedGentlemansDiscardChopMove => "Forced Gentlemans Discard Chop Move",
            Self::TrashBluff => "Trash Bluff",
            Self::TrashOrderChopMove => "Trash Order Chop Move",
            Self::Ejection => "Ejection",
            Self::Discharge => "Discharge",
            Self::FiveColorEjection => "Five Color Ejection",
            Self::UnknownTrashDischarge => "Unknown Trash Discharge",
            Self::UnknownDupeDischarge => "Unknown Dupe Discharge",
            Self::Duplication => "Duplication",
            Self::DuplicitousValue => "Duplicitous Value",
            Self::DuplicitousBlindPlay => "Duplicitous Blind Play",
            Self::DuplicitousTempo => "Duplicitous Tempo",
            Self::AssistedTrashChopMove => "Assisted Trash Chop Move",
            Self::TimeTravelChopMove => "Time Travel Chop Move",
            Self::Elimination => "Elimination",
            Self::EliminationFinesse => "Elimination Finesse",
            Self::EliminationBlindPlay => "Elimination Blind Play",
            Self::EliminationPlayClue => "Elimination Play Clue",
            Self::EliminationRiding => "Elimination Riding",
            Self::EliminationSelfChopMove => "Elimination Self Chop Move",
            Self::TrashTouchElimination => "Trash Touch Elimination",
            Self::FivePull => "Five Pull",
            Self::FiveNumberEjection => "Five Number Ejection",
            Self::FiveNumberDischarge => "Five Number Discharge",
            Self::OccupiedPlay => "Occupied Play",
            Self::OutOfOrderPlay => "Out Of Order Play",
            Self::OutOfOrderFinesse => "Out Of Order Finesse",
            Self::SuboptimalConnection => "Suboptimal Connection",
            Self::NoInformationFinesse => "No Information Finesse",
            Self::NoInformationDoubleBluff => "No Information Double Bluff",
            Self::Ignition => "Ignition",
            Self::ReplayDoubleIgnition => "Replay Double Ignition",
            Self::TrashDoubleIgnition => "Trash Double Ignition",
            Self::PokeDoubleIgnition => "Poke Double Ignition",
            Self::ChopMoveIgnition => "Chop Move Ignition",
            Self::BombDoubleIgnition => "Bomb Double Ignition",
            Self::BombTripleIgnition => "Bomb Triple Ignition",
            Self::PhantomPlayable => "Phantom Playable",
            Self::SacrificeDiscard => "Sacrifice Discard",
            Self::EchoScreamDiscard => "Echo Scream Discard",
            Self::CompositionDiscard => "Composition Discard",
            Self::RebelliousDiscard => "Rebellious Discard",
            Self::Charm => "Charm",
            Self::BlazeDiscard => "Blaze Discard",
            Self::HesitationBlindPlay => "Hesitation Blind Play",
            Self::UnnecessaryMove => "Unnecessary Move",
            Self::UnnecessaryIgnition => "Unnecessary Ignition",
            Self::UnnecessaryChopMove => "Unnecessary Chop Move",
            Self::UnnecessaryTrashPush => "Unnecessary Trash Push",
            Self::Priority => "Priority",
            Self::Extra => "Extra",
            Self::TransferChopMove => "Transfer Chop Move",
            Self::MisplayChopMove => "Misplay Chop Move",
            Self::DoubleOrderChopMove => "Double Order Chop Move",
            Self::SpilloverChopMove => "Spillover Chop Move",
            Self::NegativeSelfChopMove => "Negative Self Chop Move",
            Self::OutOfPositionEjection => "Out Of Position Ejection",
            Self::StackedEjection => "Stacked Ejection",
            Self::DoubleEjection => "Double Ejection",
            Self::PromiseClue => "Promise Clue",
            Self::PromiseDiscard => "Promise Discard",
            Self::TrashPushDischarge => "Trash Push Discharge",
            Self::TrashPushEjection => "Trash Push Ejection",
            Self::BadChopMoveEjection => "Bad Chop Move Ejection",
            Self::RankChoiceEjection => "Rank Choice Ejection",
            Self::TrashEjection => "Trash Ejection",
            Self::ReplayEjection => "Replay Ejection",
            Self::PokeEjection => "Poke Ejection",
            Self::CautiousGenerationDiscard => "Cautious Generation Discard",
            Self::UnknownTrashCharm => "Unknown Trash Charm",
            Self::JunkCharm => "Junk Charm",
            Self::OutOfPositionDischarge => "Out Of Position Discharge",
            Self::StackedDischarge => "Stacked Discharge",
            Self::BadTrashFinesseEjection => "Bad Trash Finesse Ejection",
            Self::TrashFinessePushEjection => "Trash Finesse Push Ejection",
            Self::JustInTimeFix => "Just In Time Fix",
            Self::EliminationRewrite => "Elimination Rewrite",
            Self::NegativeBlindPlay => "Negative Blind Play",
            Self::ContinuationClue => "Continuation Clue",
            Self::TrashPull => "Trash Pull",
            Self::FakeSave => "Fake Save",
            Self::UnpromptablePredecessorSave => "Unpromptable Predecessor Save",
            Self::SelfColorBluff => "Self Color Bluff",
            Self::SelfColorDoubleBluff => "Self Color Double Bluff",
            Self::EliminationBluff => "Elimination Bluff",
            Self::KnownPriorityBluff => "Known Priority Bluff",
            Self::PestilentTripleBluff => "Pestilent Triple Bluff",
            Self::PassBluff => "Pass Bluff",
            Self::PurgeBluff => "Purge Bluff",
            Self::AmbiguousFinessePassBack => "Ambiguous Finesse Pass Back",
            Self::CertainPriorityFinesse => "Certain Priority Finesse",
            Self::PatchFinesse => "Patch Finesse",
            Self::SurreptitiousFinesse => "Surreptitious Finesse",
            Self::InvertedPriorityFinesse => "Inverted Priority Finesse",
            Self::LieComponentFinesse => "Lie Component Finesse",
            Self::DeclinedFiveFinesse => "Declined Five Finesse",
            Self::RankChoiceSaveFinesse => "Rank Choice Save Finesse",
            Self::Retraction => "Retraction",
            Self::UnrevealedBluff => "Unrevealed Bluff",
            Self::PermissionToDiscard => "Permission To Discard",
        }
    }

    /// The hanabi.github.io section that documents this move, as linked from
    /// the variant's documentation. `None` only for [`Self::Retraction`],
    /// which is audit metadata without a convention page.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        clippy::match_same_arms,
        reason = "one arm per move kind; some kinds share a section"
    )]
    pub const fn documentation_url(self) -> Option<&'static str> {
        match self {
            Self::PlayClue => Some("https://hanabi.github.io/beginner/play-clues/"),
            Self::SaveClue => Some("https://hanabi.github.io/beginner/save-clues/"),
            Self::FiveStall => {
                Some("https://hanabi.github.io/level-2/#the-5-stall-cluing-off-chop-5s")
            }
            Self::Prompt => Some("https://hanabi.github.io/level-1/#the-prompt"),
            Self::Finesse => Some("https://hanabi.github.io/level-1/#the-finesse"),
            Self::ReverseFinesse => Some("https://hanabi.github.io/level-2/#the-reverse-finesse"),
            Self::SelfFinesse => Some("https://hanabi.github.io/level-2/#the-self-finesse"),
            Self::LayeredFinesse => Some("https://hanabi.github.io/level-5/#the-layered-finesse"),
            Self::HiddenFinesse => Some("https://hanabi.github.io/level-5/#the-hidden-finesse"),
            Self::ClandestineFinesse => {
                Some("https://hanabi.github.io/level-5/#the-clandestine-finesse")
            }
            Self::QueuedFinesse => Some("https://hanabi.github.io/level-5/#the-queued-finesse"),
            Self::AmbiguousFinesse => {
                Some("https://hanabi.github.io/level-5/#the-ambiguous-finesse")
            }
            Self::FixClue => Some("https://hanabi.github.io/level-3/#the-fix-clue"),
            Self::SarcasticDiscard => {
                Some("https://hanabi.github.io/level-3/#the-sarcastic-discard-sd")
            }
            Self::ChopMove => Some("https://hanabi.github.io/level-4/#chop-moves"),
            Self::OrderChopMove => {
                Some("https://hanabi.github.io/level-4/#the-order-chop-move-ocm")
            }
            Self::TrashChopMove => {
                Some("https://hanabi.github.io/level-4/#the-trash-chop-move-tcm")
            }
            Self::FiveChopMove => Some("https://hanabi.github.io/level-4/#the-5s-chop-move-5cm"),
            Self::TempoClue => Some("https://hanabi.github.io/level-6/#the-tempo-clue"),
            Self::TempoClueChopMove => {
                Some("https://hanabi.github.io/level-6/#the-tempo-clue-chop-move-tccm")
            }
            Self::ScreamDiscard => {
                Some("https://hanabi.github.io/level-7/#the-scream-discard-chop-move-sdcm")
            }
            Self::ShoutDiscard => {
                Some("https://hanabi.github.io/level-7/#the-shout-discard-chop-move")
            }
            Self::GenerationDiscard => {
                Some("https://hanabi.github.io/level-7/#the-generation-discard")
            }
            Self::PositionalDiscard => Some(
                "https://hanabi.github.io/level-8/#the-positional-discard-indicating-a-play-with-a-discard",
            ),
            Self::PositionalMisplay => Some(
                "https://hanabi.github.io/level-8/#the-positional-misplay-indicating-a-play-with-a-misplay",
            ),
            Self::DoublePositionalMisplay => Some(
                "https://hanabi.github.io/level-8/#the-double-positional-misplay-indicating-two-plays-with-a-misplay",
            ),
            Self::DistributionClue => {
                Some("https://hanabi.github.io/level-8/#the-distribution-clue")
            }
            Self::Stall => Some("https://hanabi.github.io/level-9/#stalling-situations"),
            Self::EarlyGameStall => {
                Some("https://hanabi.github.io/level-9/#the-early-game-severity-1-stalling")
            }
            Self::DoubleDiscardAvoidance => Some(
                "https://hanabi.github.io/level-9/#double-discard-situations--double-discard-avoidance-dda-severity-2-stalling",
            ),
            Self::LockedHandSave => {
                Some("https://hanabi.github.io/level-9/#the-locked-hand-save-lhs")
            }
            Self::FillInClue => Some("https://hanabi.github.io/level-9/#the-fill-in-clue"),
            Self::AnxietyPlay => Some(
                "https://hanabi.github.io/level-9/#the-anxiety-play-forcing-a-locked-player-to-play",
            ),
            Self::EightClueSave => Some("https://hanabi.github.io/level-9/#the-8-clue-save-8cs"),
            Self::Burn => Some("https://hanabi.github.io/level-8/#burning-end-game-stalling"),
            Self::TransferDiscard => {
                Some("https://hanabi.github.io/level-10/#the-gentlemans-discard-gd")
            }
            Self::GentlemansDiscard => {
                Some("https://hanabi.github.io/level-10/#the-gentlemans-discard-gd")
            }
            Self::LayeredGentlemansDiscard => {
                Some("https://hanabi.github.io/level-10/#the-layered-gentlemans-discard")
            }
            Self::BatonDiscard => Some("https://hanabi.github.io/level-10/#the-baton-discard-bd"),
            Self::SarcasticFinesse => {
                Some("https://hanabi.github.io/level-10/#the-sarcastic-finesse")
            }
            Self::CertainFinesse => {
                Some("https://hanabi.github.io/level-10/#the-certain-finesse--the-certain-discard")
            }
            Self::CertainDiscard => {
                Some("https://hanabi.github.io/level-10/#the-certain-finesse--the-certain-discard")
            }
            Self::CompositionFinesse => {
                Some("https://hanabi.github.io/level-10/#the-composition-finesse")
            }
            Self::Clarity => Some("https://hanabi.github.io/level-6/#clarity-principle-part-1"),
            Self::Bluff => Some("https://hanabi.github.io/level-11/#the-bluff"),
            Self::SelfBluff => Some("https://hanabi.github.io/level-11/#the-self-bluff"),
            Self::ThreeBluff => Some("https://hanabi.github.io/level-13/#the-3-bluff"),
            Self::CriticalColorBluff => {
                Some("https://hanabi.github.io/level-13/#the-critical-color-bluff-ccb")
            }
            Self::HardBluff => Some("https://hanabi.github.io/level-13/#the-hard-bluff"),
            Self::GoodTouchBluff => Some("https://hanabi.github.io/level-13/#the-good-touch-bluff"),
            Self::DoubleBluff => Some("https://hanabi.github.io/level-15/#the-double-bluff"),
            Self::HardDoubleBluff => {
                Some("https://hanabi.github.io/level-15/#the-hard-double-bluff")
            }
            Self::PestilentDoubleBluff => {
                Some("https://hanabi.github.io/level-15/#the-pestilent-double-bluff-pdb")
            }
            Self::SelfishClue => Some("https://hanabi.github.io/level-12/#the-selfish-clue"),
            Self::SelfishFinesse => Some(
                "https://hanabi.github.io/level-12/#the-selfish-finesse-a-finesse-through-your-own-hand",
            ),
            Self::StaleOnesClue => Some("https://hanabi.github.io/level-12/#the-stale-1s-clue"),
            Self::FocusInversion => Some("https://hanabi.github.io/level-12/#focus-inversion"),
            Self::Context => Some("https://hanabi.github.io/level-12/#context"),
            Self::TrashPush => Some("https://hanabi.github.io/level-14/#the-trash-push"),
            Self::TrashPushPrompt => Some(
                "https://hanabi.github.io/level-14/#the-trash-push-prompt--the-trash-push-finesse",
            ),
            Self::TrashPushFinesse => Some(
                "https://hanabi.github.io/level-14/#the-trash-push-prompt--the-trash-push-finesse",
            ),
            Self::TrashFinesse => Some("https://hanabi.github.io/level-14/#the-trash-finesse"),
            Self::ReverseTrashFinesse => {
                Some("https://hanabi.github.io/level-14/#the-reverse-trash-finesse")
            }
            Self::ForcedGentlemansDiscardChopMove => {
                Some("https://hanabi.github.io/level-14/#the-forced-gentlemans-discard-chop-move")
            }
            Self::TrashBluff => Some("https://hanabi.github.io/level-14/#the-trash-bluff"),
            Self::TrashOrderChopMove => {
                Some("https://hanabi.github.io/level-14/#the-trash-order-chop-move-tocm")
            }
            Self::Ejection => Some("https://hanabi.github.io/level-16/#ejections"),
            Self::Discharge => Some("https://hanabi.github.io/level-16/#discharges"),
            Self::FiveColorEjection => {
                Some("https://hanabi.github.io/level-16/#the-5-color-ejection-5ce")
            }
            Self::UnknownTrashDischarge => Some(
                "https://hanabi.github.io/level-16/#the-unknown-trash-discharge-1-for-1-form-utd",
            ),
            Self::UnknownDupeDischarge => {
                Some("https://hanabi.github.io/level-16/#the-unknown-dupe-discharge-udd")
            }
            Self::Duplication => {
                Some("https://hanabi.github.io/level-17/#the-duplicitous-value-clue")
            }
            Self::DuplicitousValue => {
                Some("https://hanabi.github.io/level-17/#the-duplicitous-value-clue")
            }
            Self::DuplicitousBlindPlay => {
                Some("https://hanabi.github.io/level-17/#the-duplicitous-blind-play")
            }
            Self::DuplicitousTempo => {
                Some("https://hanabi.github.io/level-17/#the-duplicitous-tempo-clue")
            }
            Self::AssistedTrashChopMove => {
                Some("https://hanabi.github.io/level-17/#the-assisted-trash-chop-move")
            }
            Self::TimeTravelChopMove => {
                Some("https://hanabi.github.io/level-17/#the-time-travel-chop-move-direct-form")
            }
            Self::Elimination => {
                Some("https://hanabi.github.io/level-18/#elimination--elimination-notes")
            }
            Self::EliminationFinesse => {
                Some("https://hanabi.github.io/level-18/#the-elimination-finesse")
            }
            Self::EliminationBlindPlay => {
                Some("https://hanabi.github.io/level-18/#the-elimination-blind-play")
            }
            Self::EliminationPlayClue => {
                Some("https://hanabi.github.io/level-18/#the-elimination-play-clue")
            }
            Self::EliminationRiding => {
                Some("https://hanabi.github.io/level-18/#the-elimination-riding-deduction")
            }
            Self::EliminationSelfChopMove => {
                Some("https://hanabi.github.io/level-18/#the-elimination-self-chop-move")
            }
            Self::TrashTouchElimination => {
                Some("https://hanabi.github.io/level-18/#trash-touch-elimination-tte")
            }
            Self::FivePull => Some("https://hanabi.github.io/level-19/#the-5-pull"),
            Self::FiveNumberEjection => {
                Some("https://hanabi.github.io/level-19/#the-5-number-ejection-5ne")
            }
            Self::FiveNumberDischarge => {
                Some("https://hanabi.github.io/level-19/#the-5-number-discharge-5nd")
            }
            Self::OccupiedPlay => Some(
                "https://hanabi.github.io/level-20/#the-occupied-play-clue--the-occupied-finesse-opc",
            ),
            Self::OutOfOrderPlay => {
                Some("https://hanabi.github.io/level-20/#the-out-of-order-play-clue-triple-o--ooo")
            }
            Self::OutOfOrderFinesse => {
                Some("https://hanabi.github.io/level-20/#the-out-of-order-finesse")
            }
            Self::SuboptimalConnection => Some(
                "https://hanabi.github.io/level-20/#the-suboptimal-prompt--the-suboptimal-finesse--the-suboptimal-bluff",
            ),
            Self::NoInformationFinesse => {
                Some("https://hanabi.github.io/level-20/#the-no-information-finesse")
            }
            Self::NoInformationDoubleBluff => {
                Some("https://hanabi.github.io/level-20/#the-no-information-double-bluff-nidb")
            }
            Self::Ignition => Some("https://hanabi.github.io/level-21/#ignition"),
            Self::ReplayDoubleIgnition => {
                Some("https://hanabi.github.io/level-21/#the-replay-double-ignition-rdi")
            }
            Self::TrashDoubleIgnition => {
                Some("https://hanabi.github.io/level-21/#the-trash-double-ignition-tdi")
            }
            Self::PokeDoubleIgnition => {
                Some("https://hanabi.github.io/level-21/#the-poke-double-ignition-pdi")
            }
            Self::ChopMoveIgnition => Some(
                "https://hanabi.github.io/level-21/#the-chop-move-ignition-cmi-with-1-card-chop-moved",
            ),
            Self::BombDoubleIgnition => {
                Some("https://hanabi.github.io/level-21/#bomb-double-ignition")
            }
            Self::BombTripleIgnition => {
                Some("https://hanabi.github.io/level-21/#bomb-triple-ignition")
            }
            Self::PhantomPlayable => {
                Some("https://hanabi.github.io/level-22/#phantom-playable-cards")
            }
            Self::SacrificeDiscard => {
                Some("https://hanabi.github.io/level-22/#the-sacrifice-discard")
            }
            Self::EchoScreamDiscard => {
                Some("https://hanabi.github.io/level-22/#the-echo-scream-discard-chop-move-esdcm")
            }
            Self::CompositionDiscard => {
                Some("https://hanabi.github.io/level-22/#the-composition-discard")
            }
            Self::RebelliousDiscard => {
                Some("https://hanabi.github.io/level-22/#the-rebellious-discard")
            }
            Self::Charm => Some("https://hanabi.github.io/level-23/#charms"),
            Self::BlazeDiscard => Some("https://hanabi.github.io/level-23/#the-blaze-discard"),
            Self::HesitationBlindPlay => {
                Some("https://hanabi.github.io/level-23/#the-hesitation-blind-play")
            }
            Self::UnnecessaryMove => Some("https://hanabi.github.io/level-24/#unnecessary-moves"),
            Self::UnnecessaryIgnition => Some(
                "https://hanabi.github.io/level-24/#unnecessary-moves-with-known-trash--ignition",
            ),
            Self::UnnecessaryChopMove => Some(
                "https://hanabi.github.io/level-24/#unnecessary-moves-with-unknown-trash-off-chop--chop-move",
            ),
            Self::UnnecessaryTrashPush => Some(
                "https://hanabi.github.io/level-24/#unnecessary-moves-with-unknown-trash-on-chop--trash-push",
            ),
            Self::Priority => {
                Some("https://hanabi.github.io/level-25/#the-priority-prompt--the-priority-finesse")
            }
            Self::Extra => Some("https://hanabi.github.io/extras/"),
            Self::TransferChopMove => {
                Some("https://hanabi.github.io/extras/chop-moves/#the-transfer-chop-move")
            }
            Self::MisplayChopMove => {
                Some("https://hanabi.github.io/extras/chop-moves/#the-misplay-chop-move")
            }
            Self::DoubleOrderChopMove => Some(
                "https://hanabi.github.io/extras/chop-moves/#double-order-chop-move-for-3-player-games",
            ),
            Self::SpilloverChopMove => {
                Some("https://hanabi.github.io/extras/chop-moves/#spillover-chop-move")
            }
            Self::NegativeSelfChopMove => {
                Some("https://hanabi.github.io/extras/chop-moves/#the-negative-self-chop-move")
            }
            Self::OutOfPositionEjection => Some(
                "https://hanabi.github.io/extras/ejection-extensions/#the-out-of-position-ejection",
            ),
            Self::StackedEjection => {
                Some("https://hanabi.github.io/extras/ejection-extensions/#the-stacked-ejection")
            }
            Self::DoubleEjection => {
                Some("https://hanabi.github.io/extras/ejection-extensions/#the-double-ejection")
            }
            Self::PromiseClue => Some(
                "https://hanabi.github.io/extras/discards-misplays/#the-promise-clue--the-promise-discard",
            ),
            Self::PromiseDiscard => Some(
                "https://hanabi.github.io/extras/discards-misplays/#the-promise-clue--the-promise-discard",
            ),
            Self::TrashPushDischarge => {
                Some("https://hanabi.github.io/extras/discharges/#the-trash-push-discharge-tpd")
            }
            Self::TrashPushEjection => {
                Some("https://hanabi.github.io/extras/ejections/#trash-push-ejection")
            }
            Self::BadChopMoveEjection => {
                Some("https://hanabi.github.io/extras/ejections/#the-bad-chop-move-ejection-bcme")
            }
            Self::RankChoiceEjection => Some(
                "https://hanabi.github.io/extras/ejections/#the-rank-choice-ejection-with-a-number-2-or-a-number-5-rce",
            ),
            Self::TrashEjection => {
                Some("https://hanabi.github.io/extras/ejections/#the-trash-ejection")
            }
            Self::ReplayEjection => {
                Some("https://hanabi.github.io/extras/ejections/#the-replay-ejection")
            }
            Self::PokeEjection => {
                Some("https://hanabi.github.io/extras/ejections/#the-poke-ejection")
            }
            Self::CautiousGenerationDiscard => Some(
                "https://hanabi.github.io/extras/discards-misplays/#the-cautious-generation-discard",
            ),
            Self::UnknownTrashCharm => {
                Some("https://hanabi.github.io/extras/charms/#the-unknown-trash-charm-utc")
            }
            Self::JunkCharm => {
                Some("https://hanabi.github.io/extras/charms/#the-junk-charm-for-1s")
            }
            Self::OutOfPositionDischarge => Some(
                "https://hanabi.github.io/extras/ejection-extensions/#the-out-of-position-dischargecharm",
            ),
            Self::StackedDischarge => Some(
                "https://hanabi.github.io/extras/ejection-extensions/#the-stacked-dischargecharm",
            ),
            Self::BadTrashFinesseEjection => Some(
                "https://hanabi.github.io/extras/ejections/#the-bad-trash-finesse-ejection--the-bad-trash-bluff-ejection",
            ),
            Self::TrashFinessePushEjection => Some(
                "https://hanabi.github.io/extras/ejections/#the-trash-finesse-push-ejection--the-trash-bluff-push-ejection",
            ),
            Self::JustInTimeFix => {
                Some("https://hanabi.github.io/extras/fix-clues/#the-just-in-time-fix-clue-jit")
            }
            Self::EliminationRewrite => Some(
                "https://hanabi.github.io/extras/miscellaneous/#the-elimination-rewrite-for-1s",
            ),
            Self::NegativeBlindPlay => {
                Some("https://hanabi.github.io/extras/miscellaneous/#the-negative-blind-play")
            }
            Self::ContinuationClue => Some(
                "https://hanabi.github.io/extras/play-clues/#the-continuation-clue-touching-both-inside-and-outside-a-layer",
            ),
            Self::TrashPull => Some("https://hanabi.github.io/extras/pushes-pulls/#the-trash-pull"),
            Self::FakeSave => Some("https://hanabi.github.io/extras/save-clues/#the-fake-save"),
            Self::UnpromptablePredecessorSave => Some(
                "https://hanabi.github.io/extras/save-clues/#saving-playable-cards-when-the-preceding-cards-are-not-promptable",
            ),
            Self::SelfColorBluff => Some(
                "https://hanabi.github.io/extras/special-bluffs/#self-color-bluffs-1-for-1-form-scb",
            ),
            Self::SelfColorDoubleBluff => {
                Some("https://hanabi.github.io/extras/special-bluffs/#self-color-double-bluff-scdb")
            }
            Self::EliminationBluff => Some(
                "https://hanabi.github.io/extras/special-bluffs/#the-elimination-bluff--the-elimination-layered-finesse",
            ),
            Self::KnownPriorityBluff => {
                Some("https://hanabi.github.io/extras/special-bluffs/#the-known-priority-bluff")
            }
            Self::PestilentTripleBluff => {
                Some("https://hanabi.github.io/extras/special-bluffs/#the-pestilent-triple-bluff")
            }
            Self::PassBluff => {
                Some("https://hanabi.github.io/extras/special-bluffs/#the-pass-bluff")
            }
            Self::PurgeBluff => Some(
                "https://hanabi.github.io/extras/special-bluffs/#the-purge-bluff-layered-bluff",
            ),
            Self::AmbiguousFinessePassBack => Some(
                "https://hanabi.github.io/extras/special-finesses/#the-ambiguous-finesse-pass-back-afpb",
            ),
            Self::CertainPriorityFinesse => Some(
                "https://hanabi.github.io/extras/special-finesses/#potential-priority-duplication--the-certain-priority-finesse-or-priority-certain-finesse",
            ),
            Self::PatchFinesse => {
                Some("https://hanabi.github.io/extras/special-finesses/#the-patch-finesse")
            }
            Self::SurreptitiousFinesse => {
                Some("https://hanabi.github.io/extras/special-finesses/#the-surreptitious-finesse")
            }
            Self::InvertedPriorityFinesse => {
                Some("https://hanabi.github.io/extras/special-finesses/#inverted-priority-finesse")
            }
            Self::LieComponentFinesse => Some(
                "https://hanabi.github.io/extras/special-finesses/#finesses-with-a-lie-component",
            ),
            Self::DeclinedFiveFinesse => {
                Some("https://hanabi.github.io/extras/special-finesses/#the-declined-5s-finesse")
            }
            Self::RankChoiceSaveFinesse => Some(
                "https://hanabi.github.io/extras/special-finesses/#the-rank-choice-save-finesse--the-rank-choice-save-bluff",
            ),
            Self::UnrevealedBluff => Some("https://hanabi.github.io/level-11/#lie-principle"),
            Self::PermissionToDiscard => {
                Some("https://hanabi.github.io/level-9/#permission-to-discard-ptd")
            }
            Self::Retraction => None,
        }
    }

    /// The Level 1-5 Finesse family that promises a deterministic blind-play
    /// connection: Finesse, Reverse, Self-, Layered, Hidden, Clandestine,
    /// Queued and Ambiguous Finesse.
    #[must_use]
    pub const fn is_basic_finesse(self) -> bool {
        matches!(
            self,
            Self::Finesse
                | Self::ReverseFinesse
                | Self::SelfFinesse
                | Self::LayeredFinesse
                | Self::HiddenFinesse
                | Self::ClandestineFinesse
                | Self::QueuedFinesse
                | Self::AmbiguousFinesse
        )
    }

    /// A Prompt or a [basic Finesse](Self::is_basic_finesse): a clue that
    /// connects through cards in other hands to its focus.
    #[must_use]
    pub const fn is_connection(self) -> bool {
        matches!(self, Self::Prompt) || self.is_basic_finesse()
    }

    /// Every Bluff move. [`Self::UnrevealedBluff`] is audit metadata, not a
    /// Bluff, and is excluded.
    #[must_use]
    pub const fn is_bluff(self) -> bool {
        matches!(
            self,
            Self::Bluff
                | Self::SelfBluff
                | Self::ThreeBluff
                | Self::CriticalColorBluff
                | Self::HardBluff
                | Self::GoodTouchBluff
                | Self::DoubleBluff
                | Self::HardDoubleBluff
                | Self::PestilentDoubleBluff
                | Self::TrashBluff
                | Self::NoInformationDoubleBluff
                | Self::SelfColorBluff
                | Self::SelfColorDoubleBluff
                | Self::EliminationBluff
                | Self::KnownPriorityBluff
                | Self::PestilentTripleBluff
                | Self::PassBluff
                | Self::PurgeBluff
        )
    }

    /// Every Ejection move, including the generic [`Self::Ejection`].
    #[must_use]
    pub const fn is_ejection(self) -> bool {
        matches!(
            self,
            Self::Ejection
                | Self::FiveColorEjection
                | Self::FiveNumberEjection
                | Self::OutOfPositionEjection
                | Self::StackedEjection
                | Self::DoubleEjection
                | Self::TrashPushEjection
                | Self::BadChopMoveEjection
                | Self::RankChoiceEjection
                | Self::TrashEjection
                | Self::ReplayEjection
                | Self::PokeEjection
                | Self::BadTrashFinesseEjection
                | Self::TrashFinessePushEjection
        )
    }

    /// Every Discharge move, including the generic [`Self::Discharge`].
    #[must_use]
    pub const fn is_discharge(self) -> bool {
        matches!(
            self,
            Self::Discharge
                | Self::UnknownTrashDischarge
                | Self::UnknownDupeDischarge
                | Self::FiveNumberDischarge
                | Self::TrashPushDischarge
                | Self::OutOfPositionDischarge
                | Self::StackedDischarge
        )
    }

    /// Every Ignition move, including the generic [`Self::Ignition`] and
    /// [`Self::UnnecessaryIgnition`]. Consumers use this family instead of
    /// maintaining subtly different lists of concrete Ignition variants.
    #[must_use]
    pub const fn is_ignition(self) -> bool {
        matches!(
            self,
            Self::Ignition
                | Self::UnnecessaryIgnition
                | Self::ReplayDoubleIgnition
                | Self::TrashDoubleIgnition
                | Self::PokeDoubleIgnition
                | Self::ChopMoveIgnition
                | Self::BombDoubleIgnition
                | Self::BombTripleIgnition
        )
    }
}
