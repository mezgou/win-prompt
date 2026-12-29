//! Only explicit preferences and opaque permissions enter this versioned schema.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

use crate::app::preferences::ReadError;
use crate::app::presentation::Anchor;
use crate::app::{AnimationMode, Binding, Preferences};
use crate::domain::period::Period;

const V1: u32 = 1;
const V2: u32 = 2;

#[derive(Deserialize)]
struct Header<'a> {
    version: u32,
    #[serde(borrow)]
    anchor: Option<&'a RawValue>,
    #[serde(borrow)]
    period: Option<&'a RawValue>,
    #[serde(borrow)]
    account: Option<&'a RawValue>,
}

impl Header<'_> {
    // Serde also accepts positional structs and externally tagged unit variants.
    // Check the JSON shapes without losing duplicate keys in a generic value tree.
    fn valid_shapes(&self) -> bool {
        let object = |raw: &RawValue| raw.get().starts_with('{');

        self.anchor.is_some_and(object)
            && self.account.is_none_or(object)
            && self.period.is_some_and(|raw| raw.get().starts_with('"'))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u32,
    #[serde(
        default,
        deserialize_with = "read_override",
        skip_serializing_if = "Option::is_none"
    )]
    animations: Option<bool>,
    tray_only: bool,
    quiet: bool,
    locked: bool,
    anchor: Placement,
    period: TimeRange,
    startup: bool,
    account: Option<Connection>,
    history: Option<[u8; 32]>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    history_paused: bool,
    pending_cleanup: bool,
}

// Only absence selects System. Even a null field would break V1 readers.
fn read_override<'de, D: Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(input).map(Some)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Connection {
    home: [u8; 32],
    cli: [u8; 32],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Placement {
    monitor: String,
    right: bool,
    bottom: bool,
    x: u32,
    y: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TimeRange {
    Today,
    SevenDays,
    ThisMonth,
}

impl Settings {
    fn valid(&self) -> bool {
        let anchor = &self.anchor;
        let monitor = &anchor.monitor;
        let valid_display = monitor.is_empty()
            || (monitor.len() <= 31
                && monitor.strip_prefix(r"\\.\DISPLAY").is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
                }));

        valid_display
            && anchor.x <= 131_072
            && anchor.y <= 131_072
            && (!self.history_paused || self.history.is_some())
            && !(self.pending_cleanup && self.history.is_some())
    }
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Preferences, ReadError> {
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(ReadError::Invalid);
    }

    let header: Header<'_> = serde_json::from_slice(bytes).map_err(|_| ReadError::Invalid)?;
    if header.version > V2 {
        return Err(ReadError::Newer);
    }

    if !header.valid_shapes() {
        return Err(ReadError::Invalid);
    }

    let stored: Settings = serde_json::from_slice(bytes).map_err(|_| ReadError::Invalid)?;
    if !stored.valid() {
        return Err(ReadError::Invalid);
    }
    let animations = match (stored.version, stored.animations) {
        (V1, None) => AnimationMode::System,
        (V2, Some(true)) => AnimationMode::On,
        (V2, Some(false)) => AnimationMode::Off,
        _ => return Err(ReadError::Invalid),
    };

    Ok(Preferences {
        tray_only: stored.tray_only,
        quiet: stored.quiet,
        animations,
        locked: stored.locked,
        anchor: Anchor {
            monitor: stored.anchor.monitor,
            right: stored.anchor.right,
            bottom: stored.anchor.bottom,
            x: stored.anchor.x,
            y: stored.anchor.y,
        },
        period: match stored.period {
            TimeRange::Today => Period::Today,
            TimeRange::SevenDays => Period::SevenDays,
            TimeRange::ThisMonth => Period::ThisMonth,
        },
        startup: stored.startup,
        account: stored.account.map(|binding| Binding {
            home: binding.home,
            cli: binding.cli,
        }),
        history: stored.history,
        history_paused: stored.history_paused,
        pending_cleanup: stored.pending_cleanup,
    })
}

pub(crate) fn encode(prefs: &Preferences) -> Option<Vec<u8>> {
    // Keep System byte-compatible with 1.0, including after removing an override.
    let (version, animations) = match prefs.animations {
        AnimationMode::System => (V1, None),
        AnimationMode::On => (V2, Some(true)),
        AnimationMode::Off => (V2, Some(false)),
    };
    let stored = Settings {
        version,
        animations,
        tray_only: prefs.tray_only,
        quiet: prefs.quiet,
        locked: prefs.locked,
        anchor: Placement {
            monitor: prefs.anchor.monitor.clone(),
            right: prefs.anchor.right,
            bottom: prefs.anchor.bottom,
            x: prefs.anchor.x,
            y: prefs.anchor.y,
        },
        period: match prefs.period {
            Period::Today => TimeRange::Today,
            Period::SevenDays => TimeRange::SevenDays,
            Period::ThisMonth => TimeRange::ThisMonth,
        },
        startup: prefs.startup,
        account: prefs.account.map(|binding| Connection {
            home: binding.home,
            cli: binding.cli,
        }),
        history: prefs.history,
        history_paused: prefs.history_paused,
        pending_cleanup: prefs.pending_cleanup,
    };

    if !stored.valid() {
        return None;
    }
    serde_json::to_vec_pretty(&stored).ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn animation_overrides_upgrade_and_restore_a_legacy_profile() {
        // A 1.0 profile independent of the current writer. Downgrading must
        // preserve placement, both bindings and the paused history decision.
        let legacy = json!({
            "version": 1, "tray_only": false, "quiet": true, "locked": true,
            "anchor": {
                "monitor": r"\\.\DISPLAY12", "right": false, "bottom": true, "x": 26, "y": 91
            },
            "period": "this_month", "startup": true,
            "account": { "home": vec![1; 32], "cli": vec![2; 32] },
            "history": vec![3; 32], "history_paused": true, "pending_cleanup": false
        });
        let mut prefs = decode(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert_eq!(prefs.animations, AnimationMode::System);
        assert_eq!(prefs.animations, Preferences::default().animations);

        for (mode, enabled) in [(AnimationMode::On, true), (AnimationMode::Off, false)] {
            prefs.animations = mode;
            let bytes = encode(&prefs).unwrap();
            let mut expected = legacy.clone();
            expected["version"] = json!(2);
            expected["animations"] = json!(enabled);
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                expected
            );
            assert_eq!(decode(&bytes).unwrap(), prefs);
        }

        prefs.animations = AnimationMode::System;
        let restored = encode(&prefs).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&restored).unwrap(),
            legacy
        );
    }

    #[test]
    fn only_v2_accepts_and_requires_an_explicit_boolean_override() {
        let bytes = encode(&consented()).unwrap();
        let base: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for (version, value) in [
            (1, Some(json!(true))),
            (1, Some(json!(null))),
            (2, None),
            (2, Some(json!(null))),
            (2, Some(json!("on"))),
            (2, Some(json!(1))),
        ] {
            let mut bad = base.clone();
            bad["version"] = json!(version);
            if let Some(value) = value {
                bad["animations"] = value;
            }
            assert_eq!(
                decode(&serde_json::to_vec(&bad).unwrap()),
                Err(ReadError::Invalid)
            );
        }
    }

    #[test]
    fn only_allowed_settings_round_trip_with_independent_consents() {
        for account in [
            None,
            Some(Binding {
                home: [1; 32],
                cli: [2; 32],
            }),
        ] {
            for history in [None, Some([3; 32])] {
                let prefs = Preferences {
                    tray_only: true,
                    quiet: true,
                    animations: AnimationMode::System,
                    locked: true,
                    anchor: Anchor {
                        monitor: r"\\.\DISPLAY12".into(),
                        right: false,
                        bottom: true,
                        x: 26,
                        y: 91,
                    },
                    startup: true,
                    period: Period::ThisMonth,
                    account,
                    history,
                    history_paused: false,
                    pending_cleanup: false,
                };

                let saved = encode(&prefs).unwrap();
                let actual = decode(&saved).unwrap();

                assert_eq!(actual, prefs);
                let fields: serde_json::Value = serde_json::from_slice(&saved).unwrap();
                assert_eq!(fields.as_object().unwrap().len(), 10);
                assert_eq!(fields["period"], "this_month");
            }
        }
    }

    #[test]
    fn malformed_settings_cannot_grant_access_or_overwrite_a_newer_file() {
        let bytes = encode(&Preferences::default()).unwrap();
        let base: serde_json::Value = serde_json::from_slice(&bytes).unwrap();

        for (key, value) in [
            ("version", json!(0)),
            ("profile", json!("private-sentinel")),
            ("account", json!(true)),
            ("history", json!([])),
            ("period", json!("last_year")),
        ] {
            let mut bad = base.clone();
            bad[key] = value;
            assert_eq!(
                decode(&serde_json::to_vec(&bad).unwrap()),
                Err(ReadError::Invalid)
            );
        }

        let mut bad = base.clone();
        bad["anchor"]["monitor"] = json!(r"C:\a\private-sentinel");
        assert_eq!(
            decode(&serde_json::to_vec(&bad).unwrap()),
            Err(ReadError::Invalid)
        );
        assert_eq!(
            decode(br#"{"version":3,"new_field":1}"#),
            Err(ReadError::Newer)
        );
        assert_eq!(
            decode(br#"{"version":1,"version":1}"#),
            Err(ReadError::Invalid)
        );
        assert_eq!(decode(&bytes[..bytes.len() - 1]), Err(ReadError::Invalid));
    }

    fn consented() -> Preferences {
        Preferences {
            account: Some(Binding {
                home: [1; 32],
                cli: [2; 32],
            }),
            history: Some([3; 32]),
            ..Default::default()
        }
    }

    #[test]
    fn malformed_field_shapes_cannot_authorize_either_source() {
        let saved = encode(&consented()).unwrap();
        let base: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        let account = &base["account"];

        for (field, invalid) in [
            ("account", json!([account["home"], account["cli"]])),
            ("anchor", json!(["", true, true, 24, 24])),
            ("period", json!({"today": null})),
        ] {
            let mut malformed = base.clone();
            malformed[field] = invalid;
            let bytes = serde_json::to_vec(&malformed).unwrap();

            assert_eq!(decode(&bytes), Err(ReadError::Invalid), "{field}");
        }
    }

    #[test]
    fn only_a_named_version_can_identify_a_newer_document() {
        assert_eq!(decode(b"[3]"), Err(ReadError::Invalid));
        assert_eq!(decode(b"[3,null,null,null]"), Err(ReadError::Invalid));
        assert_eq!(
            decode(br#"{"version":3,"anchor":[],"account":false}"#),
            Err(ReadError::Newer)
        );
    }

    #[test]
    fn nested_fields_remain_unique_and_allowlisted() {
        let prefs = Preferences {
            history_paused: true,
            period: Period::SevenDays,
            ..consented()
        };
        let document = String::from_utf8(encode(&prefs).unwrap()).unwrap();
        let home = json!(prefs.account.unwrap().home);
        let duplicate = format!(r#""h\u006fme":{home},"#);
        let valid = format!("\n  {}", document.replace("seven_days", r"seven\u005fdays"));

        assert_eq!(decode(valid.as_bytes()), Ok(prefs));

        for (name, extra) in [
            ("account", r#""other":0,"#),
            ("account", duplicate.as_str()),
            ("anchor", r#""other":0,"#),
            ("anchor", r#""\u0078":24,"#),
        ] {
            let start = format!(r#""{name}": {{"#);
            let invalid = document.replace(&start, &format!("{start}{extra}"));

            assert_ne!(document, invalid);
            assert_eq!(decode(invalid.as_bytes()), Err(ReadError::Invalid));
        }
    }

    #[test]
    fn cleanup_and_active_history_are_mutually_exclusive() {
        let prefs = Preferences {
            history: Some([1; 32]),
            pending_cleanup: true,
            ..Default::default()
        };
        assert!(encode(&prefs).is_none());
    }
}
