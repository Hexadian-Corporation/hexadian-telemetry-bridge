use crate::BUILDS;

/// Whether the file version of the game executable, such as `5.0.205.33738`, is one this schema
/// was checked against. Text that is not four numbers is never supported.
pub fn is_supported_build(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        && BUILDS.contains(&parts[..3].join(".").as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_known_patch_is_supported_whatever_its_last_number() {
        assert!(is_supported_build("5.0.205.33738"));
        assert!(is_supported_build("5.0.205.1"));
    }

    #[test]
    fn another_patch_or_an_unreadable_version_is_not() {
        for version in [
            "5.0.206.33738",
            "5.1.205.33738",
            "4.0.205.33738",
            "5.0.205",
            "5.0.205.",
            "5.0.205.x",
            "5.0.205.1.2",
            " 5.0.205.1",
            "",
        ] {
            assert!(!is_supported_build(version), "{version:?}");
        }
    }
}
