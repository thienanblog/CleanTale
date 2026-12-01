//! Rule catalog: what may be cleaned, where, and with which limits.

use serde::{Deserialize, Serialize};

use crate::Error;

const BUILTIN: &str = include_str!("../rules.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Platform {
    Macos,
    Windows,
}

impl Platform {
    pub fn current() -> Option<Platform> {
        if cfg!(target_os = "macos") {
            Some(Platform::Macos)
        } else if cfg!(target_os = "windows") {
            Some(Platform::Windows)
        } else {
            None
        }
    }
}

/// Where a rule looks. The app resolves each kind to a real folder; rules never carry free paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RootKind {
    UserCaches,
    UserLogs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Grouping {
    /// One group per sub-folder of the root.
    PerChild,
    /// The whole root is one group.
    Whole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tier {
    /// Selected by default.
    Safe,
    /// Shown but not selected by default.
    Review,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    pub en: String,
    pub vi: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub platform: Platform,
    pub root: RootKind,
    pub grouping: Grouping,
    pub min_age_hours: u32,
    pub tier: Tier,
    #[serde(default)]
    pub review_above_bytes: Option<u64>,
    /// Part of the quick scan ("app caches only"). A full scan covers every rule.
    #[serde(default)]
    pub quick: bool,
    pub title: Text,
    /// Short label for the sidebar, where `title` may not fit (Vietnamese titles run long).
    #[serde(default)]
    pub nav: Option<Text>,
    pub why: Text,
    #[serde(default)]
    pub deny: Vec<String>,
}

impl Rule {
    /// True when a direct child of the root with this name must never be touched.
    pub fn denies(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.deny.iter().any(|pattern| matches_pattern(&pattern.to_lowercase(), &name))
    }
}

/// Case-sensitive match of an already lower-cased pattern: "x", "x*", "*x" or "*x*".
fn matches_pattern(pattern: &str, name: &str) -> bool {
    let starts = pattern.starts_with('*');
    let ends = pattern.len() > 1 && pattern.ends_with('*');
    let core = pattern.trim_start_matches('*').trim_end_matches('*');
    match (starts, ends) {
        (true, true) => name.contains(core),
        (true, false) => name.ends_with(core),
        (false, true) => name.starts_with(core),
        (false, false) => name == pattern,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub rules: Vec<Rule>,
}

impl Catalog {
    /// The catalog compiled into the app.
    pub fn builtin() -> Catalog {
        Catalog::parse(BUILTIN).expect("built-in rules.toml is valid")
    }

    pub fn parse(text: &str) -> Result<Catalog, Error> {
        let catalog: Catalog = toml::from_str(text).map_err(|e| Error::Catalog(e.to_string()))?;
        let mut ids = std::collections::HashSet::new();
        for rule in &catalog.rules {
            if rule.id.is_empty() || rule.id.contains(':') || !ids.insert(rule.id.as_str()) {
                return Err(Error::Catalog(format!("rule id {:?} is empty, contains ':' or is duplicated", rule.id)));
            }
            if rule.deny.iter().any(|p| p.trim_matches('*').is_empty()) {
                return Err(Error::Catalog(format!("rule {} has an empty deny pattern", rule.id)));
            }
        }
        Ok(catalog)
    }

    pub fn rule(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.id == id)
    }

    /// Rules for one platform.
    pub fn for_platform(&self, platform: Platform) -> impl Iterator<Item = &Rule> {
        self.rules.iter().filter(move |r| r.platform == platform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_parses() {
        let catalog = Catalog::builtin();
        assert!(catalog.rule("mac.user-caches").is_some_and(|r| r.quick), "quick scan covers app caches");
        assert!(catalog.rule("mac.user-logs").is_some_and(|r| !r.quick));
    }

    #[test]
    fn deny_patterns() {
        let rule = Catalog::builtin().rule("mac.user-caches").unwrap().clone();
        for name in ["com.apple.Safari", "COM.APPLE.bird", "CloudKit", "com.linear.ShipIt", "docker-secrets-engine", "com.google.GoogleUpdater", "Sparkle_generate_appcast", ".MyApp-task-backup", "app-Backup"] {
            assert!(rule.denies(name), "{name} should be denied");
        }
        for name in ["Google", "com.vng.zalo", "Homebrew", "pip"] {
            assert!(!rule.denies(name), "{name} should be allowed");
        }
    }

    #[test]
    fn sidebar_labels_are_short() {
        // The sidebar shows `nav` (or `title`) next to a size. 16 characters stands in for the real
        // limit, measured in Be Vietnam Pro semibold 13.5px: about 112px beside "123,4 GB" in the
        // 248px sidebar. Check the width by eye when adding a label with wide letters.
        for rule in &Catalog::builtin().rules {
            let label = rule.nav.as_ref().unwrap_or(&rule.title);
            for text in [&label.en, &label.vi] {
                assert!(text.chars().count() <= 16, "{}: sidebar label {text:?} is too long", rule.id);
            }
        }
    }

    #[test]
    fn rejects_bad_catalogs() {
        let base = r#"
[[rules]]
id = "x"
platform = "macos"
root = "user-caches"
grouping = "whole"
min_age_hours = 1
tier = "safe"
title = { en = "a", vi = "a" }
why = { en = "a", vi = "a" }
"#;
        assert!(Catalog::parse(base).is_ok());
        assert!(Catalog::parse(&format!("{base}{base}")).is_err(), "duplicate id");
        assert!(Catalog::parse(&base.replace("\"x\"", "\"a:b\"")).is_err(), "colon in id");
        assert!(Catalog::parse(&base.replace("tier = \"safe\"", "tier = \"safe\"\ndeny = [\"*\"]")).is_err(), "deny everything pattern");
        assert!(Catalog::parse(&base.replace("grouping = \"whole\"", "grouping = \"whole\"\npath = \"/etc\"")).is_err(), "unknown field");
    }
}
