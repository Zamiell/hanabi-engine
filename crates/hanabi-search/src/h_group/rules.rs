use super::levels::H_GROUP_LEVELS;
use crate::HGroupProfile;

/// Executable rule group corresponding to one cumulative H-Group level.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub(super) enum HGroupRuleId {
    Basic = 1,
    BasicMoves = 2,
    BasicStrategy = 3,
    ChopMoves = 4,
    SpecialFinesses = 5,
    TempoCluesAndClarity = 6,
    EmergencyDiscards = 7,
    EndGame = 8,
    Stalling = 9,
    SpecialDiscards = 10,
    Bluffs = 11,
    Context = 12,
    IntermediateBluffs = 13,
    TrashMoves = 14,
    DoubleBluffs = 15,
    EjectionsAndDischarges = 16,
    Duplication = 17,
    Elimination = 18,
    FiveTech = 19,
    OutOfOrderPlay = 20,
    Ignition = 21,
    PhantomPlayable = 22,
    Charms = 23,
    UnnecessaryMoves = 24,
    Priority = 25,
    Extras = 26,
}

/// Semantic stage in the post-event convention transition.
///
/// The phases make precedence explicit without changing the established
/// H-Group execution order. A rule may depend on an earlier rule even when
/// that rule is disabled by the selected cumulative profile; the dependency
/// constrains ordering whenever both rules are active.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum RulePhase {
    Precedence,
    Foundation,
    Refinement,
    Specialization,
    Extension,
    Finalization,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RuleSpec {
    pub(super) id: HGroupRuleId,
    pub(super) phase: RulePhase,
    pub(super) depends_on: &'static [HGroupRuleId],
}

impl HGroupRuleId {
    /// Every rule, in level order.
    pub(super) const ALL: [Self; 26] = [
        Self::Basic,
        Self::BasicMoves,
        Self::BasicStrategy,
        Self::ChopMoves,
        Self::SpecialFinesses,
        Self::TempoCluesAndClarity,
        Self::EmergencyDiscards,
        Self::EndGame,
        Self::Stalling,
        Self::SpecialDiscards,
        Self::Bluffs,
        Self::Context,
        Self::IntermediateBluffs,
        Self::TrashMoves,
        Self::DoubleBluffs,
        Self::EjectionsAndDischarges,
        Self::Duplication,
        Self::Elimination,
        Self::FiveTech,
        Self::OutOfOrderPlay,
        Self::Ignition,
        Self::PhantomPlayable,
        Self::Charms,
        Self::UnnecessaryMoves,
        Self::Priority,
        Self::Extras,
    ];

    const fn index(self) -> usize {
        self as usize - 1
    }
}

/// Checks at compile time that `ALL` is in level order (so `index` matches
/// `H_GROUP_LEVELS`), that semantic phases never decrease along the registry,
/// and that every dependency executes before its dependent.
const fn registry_is_valid() -> bool {
    let mut rule = 0;
    while rule < HGroupRuleId::ALL.len() {
        if HGroupRuleId::ALL[rule].index() != rule {
            return false;
        }
        rule += 1;
    }
    let mut index = 0;
    while index < POST_EVENT_RULES.len() {
        let spec = POST_EVENT_RULES[index];
        if index > 0 && POST_EVENT_RULES[index - 1].phase as u8 > spec.phase as u8 {
            return false;
        }
        let mut dependency = 0;
        while dependency < spec.depends_on.len() {
            let required = spec.depends_on[dependency] as u8;
            let mut earlier = 0;
            while earlier < index && POST_EVENT_RULES[earlier].id as u8 != required {
                earlier += 1;
            }
            if earlier == index {
                return false;
            }
            dependency += 1;
        }
        index += 1;
    }
    true
}

const _: () = assert!(registry_is_valid());

/// Rules whose semantics are part of the core clue/connection reducer rather
/// than a post-event recognizer.
pub(super) const INLINE_RULES: [HGroupRuleId; 2] =
    [HGroupRuleId::Basic, HGroupRuleId::SpecialFinesses];

/// Ordered executable post-event registry. Refinements intentionally precede
/// lower-level provisional interpretations when convention semantics require
/// replacement rather than simple cumulative application.
pub(super) const POST_EVENT_RULES: [RuleSpec; 24] = [
    RuleSpec {
        id: HGroupRuleId::Priority,
        phase: RulePhase::Precedence,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::BasicMoves,
        phase: RulePhase::Foundation,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::BasicStrategy,
        phase: RulePhase::Foundation,
        depends_on: &[HGroupRuleId::BasicMoves],
    },
    RuleSpec {
        id: HGroupRuleId::Elimination,
        phase: RulePhase::Refinement,
        depends_on: &[HGroupRuleId::BasicStrategy],
    },
    RuleSpec {
        id: HGroupRuleId::TempoCluesAndClarity,
        phase: RulePhase::Refinement,
        depends_on: &[HGroupRuleId::BasicMoves],
    },
    RuleSpec {
        id: HGroupRuleId::EmergencyDiscards,
        phase: RulePhase::Refinement,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::PhantomPlayable,
        phase: RulePhase::Refinement,
        depends_on: &[HGroupRuleId::Elimination],
    },
    RuleSpec {
        id: HGroupRuleId::EndGame,
        phase: RulePhase::Specialization,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::Stalling,
        phase: RulePhase::Specialization,
        depends_on: &[HGroupRuleId::BasicMoves],
    },
    RuleSpec {
        id: HGroupRuleId::SpecialDiscards,
        phase: RulePhase::Specialization,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::Bluffs,
        phase: RulePhase::Specialization,
        depends_on: &[HGroupRuleId::BasicMoves],
    },
    RuleSpec {
        id: HGroupRuleId::Context,
        phase: RulePhase::Specialization,
        depends_on: &[HGroupRuleId::BasicStrategy],
    },
    RuleSpec {
        id: HGroupRuleId::IntermediateBluffs,
        phase: RulePhase::Extension,
        depends_on: &[HGroupRuleId::Bluffs],
    },
    RuleSpec {
        id: HGroupRuleId::TrashMoves,
        phase: RulePhase::Extension,
        depends_on: &[HGroupRuleId::SpecialDiscards],
    },
    RuleSpec {
        id: HGroupRuleId::ChopMoves,
        phase: RulePhase::Extension,
        depends_on: &[HGroupRuleId::TrashMoves],
    },
    RuleSpec {
        id: HGroupRuleId::DoubleBluffs,
        phase: RulePhase::Extension,
        depends_on: &[HGroupRuleId::IntermediateBluffs],
    },
    RuleSpec {
        id: HGroupRuleId::EjectionsAndDischarges,
        phase: RulePhase::Extension,
        depends_on: &[HGroupRuleId::DoubleBluffs],
    },
    RuleSpec {
        id: HGroupRuleId::Duplication,
        phase: RulePhase::Extension,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::FiveTech,
        phase: RulePhase::Extension,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::OutOfOrderPlay,
        phase: RulePhase::Extension,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::Ignition,
        phase: RulePhase::Extension,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::Charms,
        phase: RulePhase::Extension,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::UnnecessaryMoves,
        phase: RulePhase::Extension,
        depends_on: &[],
    },
    RuleSpec {
        id: HGroupRuleId::Extras,
        phase: RulePhase::Finalization,
        depends_on: &[],
    },
];

/// Whether the cumulative profile includes the level that introduces `rule`.
pub(super) fn rule_enabled(profile: HGroupProfile, rule: HGroupRuleId) -> bool {
    debug_assert!(
        INLINE_RULES.contains(&rule) || POST_EVENT_RULES.iter().any(|spec| spec.id == rule)
    );
    let required = H_GROUP_LEVELS[rule.index()].profile.effective_level();
    profile.effective_level() >= required
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_rule_order_matches_level_metadata() {
        for (index, rule) in HGroupRuleId::ALL.into_iter().enumerate() {
            let descriptor = H_GROUP_LEVELS[index];
            assert!(rule_enabled(descriptor.profile, rule));
            if index > 0 {
                assert!(!rule_enabled(H_GROUP_LEVELS[index - 1].profile, rule));
            }
        }
    }

    #[test]
    fn every_level_rule_has_exactly_one_execution_path() {
        let mut execution = INLINE_RULES
            .into_iter()
            .chain(POST_EVENT_RULES.map(|spec| spec.id))
            .collect::<Vec<_>>();
        execution.sort_unstable_by_key(|rule| *rule as u8);
        assert_eq!(execution, HGroupRuleId::ALL);
    }

    #[test]
    fn semantic_phases_and_dependencies_are_ordered() {
        for (index, spec) in POST_EVENT_RULES.iter().enumerate() {
            if let Some(previous) = index.checked_sub(1).map(|prior| POST_EVENT_RULES[prior]) {
                assert!(previous.phase <= spec.phase);
            }
            for dependency in spec.depends_on {
                assert!(
                    POST_EVENT_RULES[..index]
                        .iter()
                        .any(|candidate| candidate.id == *dependency),
                    "{:?} depends on {:?}, which must execute earlier",
                    spec.id,
                    dependency
                );
            }
        }
    }
}
