//! Pinned subsection inventory for the standard H-Group ruleset.
//!
//! This is deliberately more granular than the executable level registry: a
//! level-wide handler is not evidence that every named convention in that
//! chapter exists. The tests below check only that the inventory is complete
//! and unique (every pinned subsection, once, with the expected count per
//! level). They do not cross-check it against the implemented conventions.

use crate::HGroupProfile;

use super::HGroupLevel;

/// One third-level subsection in the pinned numbered or Max documentation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct HGroupDocumentationSection {
    profile: HGroupProfile,
    title: &'static str,
    source_url: &'static str,
}

/// Every third-level subsection in levels 1-25 and the Max extras index
/// pages, one per line: the level number (or `max`), the title, and the URL,
/// separated by tabs.
const H_GROUP_DOCUMENTATION_SECTIONS: &str = include_str!("coverage_sections.tsv");

fn documentation_sections() -> Vec<HGroupDocumentationSection> {
    H_GROUP_DOCUMENTATION_SECTIONS
        .lines()
        .map(|line| {
            let mut fields = line.split('\t');
            let mut field = || fields.next().expect("each section has three fields");
            let profile = match field() {
                "max" => HGroupProfile::Max,
                level => HGroupProfile::Level(
                    HGroupLevel::try_from(level.parse::<u8>().expect("a level number"))
                        .expect("a numbered level"),
                ),
            };
            HGroupDocumentationSection {
                profile,
                title: field(),
                source_url: field(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn pinned_subsection_sources_are_complete_and_unique() {
        let sections = documentation_sections();
        assert_eq!(sections.len(), 357);
        let mut urls = HashSet::new();
        for section in sections {
            assert_ne!(section.title, "");
            assert!(section.source_url.starts_with("https://hanabi.github.io/"));
            assert!(
                urls.insert(section.source_url),
                "duplicate source URL: {}",
                section.source_url
            );
        }
    }

    #[test]
    fn pinned_subsection_counts_cover_every_numbered_level_and_max() {
        let sections = documentation_sections();
        let expected = [
            19, 11, 9, 9, 9, 10, 8, 10, 11, 7, 11, 10, 7, 9, 8, 6, 6, 11, 15, 7, 9, 8, 4, 5, 11,
        ];
        for (index, expected_count) in expected.into_iter().enumerate() {
            let level = HGroupLevel::try_from(
                u8::try_from(index + 1).expect("the numbered level fits in u8"),
            )
            .expect("levels 1 through 25 exist");
            let count = sections
                .iter()
                .filter(|section| section.profile == HGroupProfile::Level(level))
                .count();
            assert_eq!(
                count,
                expected_count,
                "incomplete Level {} inventory",
                index + 1
            );
        }
        assert_eq!(
            sections
                .iter()
                .filter(|section| section.profile == HGroupProfile::Max)
                .count(),
            127
        );
    }
}
