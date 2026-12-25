use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize, Debug, Clone, Default)]
pub struct Rule {
    #[serde(default)]
    pub action: String,
    pub os: Option<OsRule>,
    pub features: Option<BTreeMap<String, bool>>,
}

#[derive(Deserialize, Serialize, Debug, Clone, Default)]
pub struct OsRule {
    pub name: Option<String>,
    pub version: Option<String>,
    pub arch: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Features {
    pub demo: bool,
    pub custom_resolution: bool,
    pub quick_play: bool,
}

pub fn current_os() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    }
}

fn current_arch() -> &'static str {
    if cfg!(target_arch = "x86") {
        "x86"
    } else if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    }
}

fn os_version() -> &'static str {
    if cfg!(target_os = "windows") {
        "10.0"
    } else {
        "0"
    }
}

fn feature_value(name: &str, f: &Features) -> bool {
    match name {
        "is_demo_user" => f.demo,
        "has_custom_resolution" => f.custom_resolution,
        "has_quick_plays_support"
        | "is_quick_play_singleplayer"
        | "is_quick_play_multiplayer"
        | "is_quick_play_realms" => f.quick_play,
        _ => false,
    }
}

fn rule_matches(r: &Rule, f: &Features) -> bool {
    if let Some(os) = &r.os {
        if let Some(name) = &os.name {
            if name != current_os() {
                return false;
            }
        }
        if let Some(arch) = &os.arch {
            if arch != current_arch() {
                return false;
            }
        }
        if let Some(ver) = &os.version {
            let ok = regex_lite::Regex::new(ver)
                .map(|re| re.is_match(os_version()))
                .unwrap_or(false);
            if !ok {
                return false;
            }
        }
    }
    if let Some(feats) = &r.features {
        for (k, want) in feats {
            if feature_value(k, f) != *want {
                return false;
            }
        }
    }
    true
}

/// Aturan ala Mojang: default tolak, tiap rule yang cocok menimpa hasil
/// dengan `allow`/`disallow`. Tanpa rules berarti diizinkan.
pub fn allowed(rules: Option<&Vec<Rule>>, f: &Features) -> bool {
    let Some(rules) = rules else { return true };
    if rules.is_empty() {
        return true;
    }
    let mut allow = false;
    for r in rules {
        if rule_matches(r, f) {
            allow = r.action == "allow";
        }
    }
    allow
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(json: &str) -> Vec<Rule> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn no_rules_allows() {
        assert!(allowed(None, &Features::default()));
        assert!(allowed(Some(&vec![]), &Features::default()));
    }

    #[test]
    fn os_rules_pick_current_platform() {
        let r = rules(
            r#"[
                {"action":"allow","os":{"name":"osx"}},
                {"action":"allow","os":{"name":"windows"}}
            ]"#,
        );
        let expect = cfg!(target_os = "windows");
        assert_eq!(allowed(Some(&r), &Features::default()), expect);

        let other = rules(r#"[{"action":"allow","os":{"name":"linux"}}]"#);
        let allow_other = cfg!(target_os = "linux");
        assert_eq!(allowed(Some(&other), &Features::default()), allow_other);
    }

    #[test]
    fn feature_rules_default_off() {
        let r = rules(r#"[{"action":"allow","features":{"has_custom_resolution":true}}]"#);
        assert!(!allowed(Some(&r), &Features::default()));
        let on = Features { custom_resolution: true, ..Default::default() };
        assert!(allowed(Some(&r), &on));
    }

    #[test]
    fn disallow_overrides_allow() {
        let r = rules(
            r#"[
                {"action":"allow"},
                {"action":"disallow","os":{"name":"windows"}}
            ]"#,
        );
        assert_eq!(allowed(Some(&r), &Features::default()), !cfg!(target_os = "windows"));
    }
}
