//! The version range a need asks for: telo's grammar, a conjunction of `>=`, `>`, `<=` and `<`. No Node twin.

use std::cmp::Ordering;

use telorun_release_signature::compare_semver;

/// Whether `version` satisfies every comparator of `range`. A range or a version that does not read is satisfied by
/// nothing: "cannot tell" is never a yes. Build metadata is ignored.
pub fn accepts(range: &str, version: &str) -> bool {
    let mut terms = range.split([' ', '\t', '\n', '\r', ',']).filter(|term| !term.is_empty()).peekable();
    terms.peek().is_some() && terms.all(|term| satisfies(term, version) == Some(true))
}

fn satisfies(term: &str, version: &str) -> Option<bool> {
    let of = |operator: &str| term.strip_prefix(operator).and_then(|bound| compare_semver(version, bound));
    // The longer operators first: `>` begins `>=` too.
    if term.starts_with(">=") {
        of(">=").map(Ordering::is_ge)
    } else if term.starts_with("<=") {
        of("<=").map(Ordering::is_le)
    } else if term.starts_with('>') {
        of(">").map(Ordering::is_gt)
    } else {
        of("<").map(Ordering::is_lt)
    }
}

#[cfg(test)]
mod tests {
    use super::accepts;

    #[test]
    fn a_range_is_a_conjunction_of_comparators() {
        for (range, version, accepted) in [
            (">=15.0.0", "18.7.0", true),
            (">=15.0.0 <16.0.0", "15.9.1", true),
            (">=15.0.0,<16.0.0", "16.0.0", false),
            (">15.0.0", "15.0.0", false),
            ("<=15.0.0", "15.0.0+build.7", true),
            (">=15.0.0", "15.0.0-rc.1", false),
            ("^15.0.0", "15.0.0", false),
            ("15.0.0", "15.0.0", false),
            ("", "15.0.0", false),
            (">=15.0.0", "fifteen", false),
        ] {
            assert_eq!(accepts(range, version), accepted, "{range} {version}");
        }
    }
}
