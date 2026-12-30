//! What changed in each version, as told in the releases on GitHub (in English), and for
//! the first two in the history of the code. It comes with the program, so it can be read
//! without a connection. Add each new version on top of `assets/changelog.md`.

const ALL: &str = include_str!("../assets/changelog.md");

#[derive(Debug, PartialEq, Eq)]
pub struct Version {
    pub version: &'static str,
    pub date: &'static str,
    /// Markdown without headings, which the window cannot draw: they are bold lines.
    pub body: String,
}

/// The newest one first.
pub fn all() -> Vec<Version> {
    let parts = ALL
        .split("\n## ")
        .map(|part| part.trim_start_matches("## "));
    parts
        .filter_map(|part| {
            let (head, rest) = part.split_once('\n')?;
            // Under Windows git may end lines in its way.
            let (version, date) = head.trim_end().split_once(' ')?;
            let lines = rest
                .trim()
                .lines()
                .map(|line| match line.strip_prefix("### ") {
                    Some(heading) => format!("**{heading}**"),
                    None => line.to_string(),
                });
            let body = lines.collect::<Vec<_>>().join("\n");
            Some(Version {
                version,
                date,
                body,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::StyledText;

    #[test]
    fn every_version_is_told_in_words_the_window_can_draw() {
        let all = all();
        assert_eq!(all.last().map(|v| v.version), Some("0.1.0"));
        assert!(all.iter().any(|v| v.version == env!("CARGO_PKG_VERSION")));
        for version in all {
            assert_eq!(version.date.len(), 10, "{}", version.version);
            assert!(
                StyledText::from_markdown(&version.body).is_ok(),
                "{}",
                version.version
            );
        }
    }
}
