//! "What's new": after an update to a new minor version, the preview shows one dismissible card once, with up to
//! three points taken from this version's CHANGELOG section. Never on a first install, never twice.
//!
//! The version the user last saw is a one-line file next to the settings (`whats-new`), written when the page has
//! shown the card or, without a card, at startup; the settings file itself is untouched.

use std::path::{Path, PathBuf};

use serde::Serialize;

const CHANGELOG: &str = include_str!("../../CHANGELOG.md");
/// At most this many points on the card.
pub const MAX_POINTS: usize = 3;

/// The card the page shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Card {
    pub version: String,
    pub points: Vec<String>,
}

/// What to do at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Show the card; record the version once the page has shown it.
    Show,
    /// No card, but remember this version (first install, patch update, downgrade).
    Record,
    /// Already recorded.
    Nothing,
}

/// `(major, minor)` of a version like `1.2.0` or `1.2.0-rc.1`.
fn minor(version: &str) -> Option<(u64, u64)> {
    let mut parts = version.trim().split(['.', '-', '+']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// `seen` is the recorded version (`None` when nothing was recorded); `existing_user` says the settings file was
/// there before this start, so a missing record means an update from a release that didn't keep one.
pub fn decide(seen: Option<&str>, current: &str, existing_user: bool) -> Decision {
    let seen = seen.map(str::trim).filter(|s| !s.is_empty());
    match seen {
        Some(seen) if seen == current.trim() => Decision::Nothing,
        Some(seen) => match (minor(seen), minor(current)) {
            (Some(old), Some(new)) if old < new => Decision::Show,
            _ => Decision::Record,
        },
        None if existing_user => Decision::Show,
        None => Decision::Record,
    }
}

/// The bold lead of each entry in `version`'s section (`- **Lead.** rest`), in order, at most [`MAX_POINTS`],
/// without the final full stop. Entries without a bold lead are skipped.
pub fn points(changelog: &str, version: &str) -> Vec<String> {
    let heading = format!("## [{version}]");
    let mut inside = false;
    let mut out = Vec::new();
    for line in changelog.lines() {
        if line.starts_with("## ") {
            if inside {
                break;
            }
            inside = line.starts_with(&heading);
            continue;
        }
        if !inside {
            continue;
        }
        let Some(rest) = line.strip_prefix("- **") else {
            continue;
        };
        let Some(end) = rest.find("**") else {
            continue;
        };
        let lead = rest[..end].trim().trim_end_matches(['.', ':']).trim();
        if !lead.is_empty() {
            out.push(lead.to_string());
        }
        if out.len() == MAX_POINTS {
            break;
        }
    }
    out
}

fn record_path(dir: &Path) -> PathBuf {
    dir.join("whats-new")
}

fn read_seen(dir: &Path) -> Option<String> {
    std::fs::read_to_string(record_path(dir)).ok()
}

/// Writes `version` as the last one seen (temp file and rename, so a crash never leaves half a line).
pub fn record(dir: &Path, version: &str) {
    let path = record_path(dir);
    let temp = dir.join(".whats-new.tmp");
    let written = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&temp, format!("{version}\n")))
        .and_then(|()| std::fs::rename(&temp, &path));
    if let Err(error) = written {
        eprintln!("arcade-look: could not remember the version for What's new: {error}");
        let _ = std::fs::remove_file(&temp);
    }
}

/// Startup: the card to show this run, if any. `existing_user` must be read before the settings file is created.
pub fn check_in(dir: &Path, current: &str, existing_user: bool) -> Option<Card> {
    match decide(read_seen(dir).as_deref(), current, existing_user) {
        Decision::Nothing => None,
        Decision::Record => {
            record(dir, current);
            None
        }
        Decision::Show => {
            let points = points(CHANGELOG, current);
            if points.is_empty() {
                // Nothing to say (a version without bold entries): don't show an empty card.
                record(dir, current);
                return None;
            }
            Some(Card {
                version: current.to_string(),
                points,
            })
        }
    }
}

/// [`check_in`] for this build and Look's settings folder. Test runs (Link's isolated runner) never get the card,
/// so it can't cover what the native checks look at; the page's own checks cover the card.
pub fn check(existing_user: bool) -> Option<Card> {
    if std::env::var_os("ARCADE_E2E_RUN").is_some() {
        return None;
    }
    check_in(
        &crate::config::dir(),
        env!("CARGO_PKG_VERSION"),
        existing_user,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_new_minor_version_shows_the_card() {
        assert_eq!(decide(None, "1.2.0", false), Decision::Record);
        assert_eq!(decide(None, "1.2.0", true), Decision::Show);
        assert_eq!(decide(Some("1.1.4\n"), "1.2.0", true), Decision::Show);
        assert_eq!(decide(Some("0.9.3"), "1.0.0", true), Decision::Show);
        assert_eq!(decide(Some("1.2.0"), "1.2.0", true), Decision::Nothing);
        assert_eq!(decide(Some("1.2.0-rc.1"), "1.2.0", true), Decision::Record);
        assert_eq!(decide(Some("1.2.0"), "1.2.1", true), Decision::Record);
        assert_eq!(decide(Some("1.3.0"), "1.2.0", true), Decision::Record);
        assert_eq!(decide(Some("garbage"), "1.2.0", true), Decision::Record);
        assert_eq!(decide(Some(""), "1.2.0", false), Decision::Record);
    }

    #[test]
    fn points_are_the_bold_leads_of_the_version_section() {
        let log = "# Changelog\n\n## [Unreleased]\n\n- **Not this.**\n\n## [1.2.0] - 2026-12-11\n\n### Added\n\n\
                   - **One.** text\n- plain entry\n- **Two:** text\n\n### Changed\n\n- **Three.** x\n- **Four.** y\n\n\
                   ## [1.1.4] - 2026-12-11\n\n- **Old.**\n";
        assert_eq!(points(log, "1.2.0"), ["One", "Two", "Three"]);
        assert_eq!(points(log, "1.1.4"), ["Old"]);
        assert!(points(log, "9.9.9").is_empty());
    }

    #[test]
    fn this_versions_changelog_has_points() {
        let points = points(CHANGELOG, env!("CARGO_PKG_VERSION"));
        assert!(
            !points.is_empty() && points.len() <= MAX_POINTS,
            "{points:?}"
        );
    }

    #[test]
    fn check_in_shows_once_and_never_on_first_install() {
        let dir = std::env::temp_dir().join(format!("look-whatsnew-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let version = env!("CARGO_PKG_VERSION");
        // First install: recorded, no card.
        assert_eq!(check_in(&dir, version, false), None);
        assert_eq!(read_seen(&dir).as_deref().map(str::trim), Some(version));
        // An update from the previous minor shows it until the page reports it shown.
        record(&dir, "0.0.1");
        let card = check_in(&dir, version, true).expect("card");
        assert_eq!(card.version, version);
        assert!(check_in(&dir, version, true).is_some());
        record(&dir, version);
        assert_eq!(check_in(&dir, version, true), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
