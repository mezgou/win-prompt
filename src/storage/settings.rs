//! Only explicit preferences and opaque permissions enter this versioned schema.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

use crate::app::preferences::ReadError;
use crate::app::presentation::Anchor;
use crate::app::{Binding, EffectMode, Preferences, WidgetScale};
use crate::domain::period::Period;

const V1: u32 = 1;
const V2: u32 = 2;
const V3: u32 = 3;
const V4: u32 = 4;
const V5: u32 = 5;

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
    #[serde(
        default,
        deserialize_with = "read_override",
        skip_serializing_if = "Option::is_none"
    )]
    transparency: Option<bool>,
    #[serde(
        default,
        deserialize_with = "read_override",
        skip_serializing_if = "Option::is_none"
    )]
    widget_scale: Option<i64>,
    #[serde(
        default,
        deserialize_with = "read_override",
        skip_serializing_if = "Option::is_none"
    )]
    compact_api: Option<bool>,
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

// Omission and explicit null are distinct, including in older schemas.
fn read_override<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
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
    if header.version > V5 {
        return Err(ReadError::Newer);
    }

    if !header.valid_shapes() {
        return Err(ReadError::Invalid);
    }

    let stored: Settings = serde_json::from_slice(bytes).map_err(|_| ReadError::Invalid)?;
    let compatible = matches!(
        (
            stored.version,
            stored.compact_api,
            stored.transparency,
            stored.widget_scale,
            stored.animations
        ),
        (V1, None, None, None, None)
            | (V2, None, None, None, Some(_))
            | (V3, None, None, _, _)
            | (V4, None, Some(_), _, _)
            | (V5, Some(true), _, _, _)
    );
    if !stored.valid() || !compatible {
        return Err(ReadError::Invalid);
    }
    // An unsupported percentage affects only size. Never clamp to a nearby
    // choice or rewrite an otherwise valid profile just because it was read.
    let widget_scale = WidgetScale::ALL
        .into_iter()
        .find(|&scale| Some(scale as i64) == stored.widget_scale)
        .unwrap_or_default();

    Ok(Preferences {
        tray_only: stored.tray_only,
        quiet: stored.quiet,
        compact_api: stored.compact_api.unwrap_or_default(),
        animations: EffectMode::from_override(stored.animations),
        transparency: EffectMode::from_override(stored.transparency),
        widget_scale,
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
    // Write the oldest format that preserves all explicit choices.
    let animations = prefs.animations.as_override();
    let transparency = prefs.transparency.as_override();
    let widget_scale =
        (prefs.widget_scale != WidgetScale::default()).then_some(prefs.widget_scale as i64);
    let version = match (prefs.compact_api, transparency, widget_scale, animations) {
        (true, _, _, _) => V5,
        (_, Some(_), _, _) => V4,
        (_, _, Some(_), _) => V3,
        (_, _, _, Some(_)) => V2,
        _ => V1,
    };
    let stored = Settings {
        version,
        animations,
        transparency,
        widget_scale,
        compact_api: prefs.compact_api.then_some(true),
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
        assert_eq!(prefs.animations, EffectMode::System);
        assert_eq!(prefs.animations, Preferences::default().animations);

        for (mode, enabled) in [(EffectMode::On, true), (EffectMode::Off, false)] {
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

        prefs.animations = EffectMode::System;
        let restored = encode(&prefs).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&restored).unwrap(),
            legacy
        );
    }

    #[test]
    fn widget_scale_round_trips_and_restores_the_original_settings_format() {
        for animations in [EffectMode::System, EffectMode::On, EffectMode::Off] {
            let mut prefs = Preferences {
                animations,
                locked: true,
                history_paused: true,
                ..consented()
            };
            let original = encode(&prefs).unwrap();
            assert_eq!(
                decode(&original).unwrap().widget_scale,
                WidgetScale::Percent100
            );

            for scale in WidgetScale::ALL {
                prefs.widget_scale = scale;
                let saved = encode(&prefs).unwrap();
                assert_eq!(decode(&saved).unwrap(), prefs);
                if scale == WidgetScale::Percent100 {
                    assert_eq!(saved, original);
                } else {
                    let fields: serde_json::Value = serde_json::from_slice(&saved).unwrap();
                    assert_eq!(fields["version"], 3);
                    assert_eq!(fields["widget_scale"], scale as u8);
                }
            }
        }
    }

    #[test]
    fn transparency_preserves_every_older_format_and_both_permissions() {
        use EffectMode::{Off, On, System};

        for animations in [System, On, Off] {
            for widget_scale in WidgetScale::ALL {
                let mut prefs = Preferences {
                    animations,
                    widget_scale,
                    history_paused: true,
                    ..consented()
                };
                let original = encode(&prefs).unwrap();
                assert_eq!(decode(&original).unwrap().transparency, System);
                for (choice, enabled) in [(On, true), (Off, false)] {
                    prefs.transparency = choice;
                    let saved = encode(&prefs).unwrap();
                    let mut expected: serde_json::Value =
                        serde_json::from_slice(&original).unwrap();
                    expected["version"] = json!(4);
                    expected["transparency"] = json!(enabled);
                    assert_eq!(
                        serde_json::from_slice::<serde_json::Value>(&saved).unwrap(),
                        expected
                    );
                    prefs = decode(&saved).unwrap();
                    assert_eq!(prefs.transparency, choice);
                }
                prefs.transparency = System;
                assert_eq!(encode(&prefs).unwrap(), original);
            }
        }
    }

    #[test]
    fn compact_api_is_opt_in_and_disabling_restores_the_original_file_format() {
        let mut prefs = Preferences {
            history_paused: true,
            ..consented()
        };
        for version in V1..=V4 {
            match version {
                V2 => prefs.animations = EffectMode::Off,
                V3 => prefs.widget_scale = WidgetScale::Percent80,
                V4 => prefs.transparency = EffectMode::On,
                _ => {}
            }
            let original = encode(&prefs).unwrap();
            let mut fields: serde_json::Value = serde_json::from_slice(&original).unwrap();
            assert_eq!(fields["version"], version);
            assert!(fields.get("compact_api").is_none());
            assert!(!decode(&original).unwrap().compact_api);

            fields["compact_api"] = json!(true);
            assert_eq!(
                decode(&serde_json::to_vec(&fields).unwrap()),
                Err(ReadError::Invalid)
            );
            prefs.compact_api = true;
            fields["version"] = json!(V5);
            let saved = encode(&prefs).unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&saved).unwrap(),
                fields
            );
            prefs = decode(&saved).unwrap();
            assert!(prefs.compact_api);

            prefs.compact_api = false;
            assert_eq!(encode(&prefs).unwrap(), original);
        }
    }

    #[test]
    fn v5_requires_explicit_compact_api_opt_in() {
        let bytes = encode(&consented()).unwrap();
        let mut fields: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let read = |fields: &serde_json::Value| decode(&serde_json::to_vec(fields).unwrap());
        fields["version"] = json!(V5);
        assert_eq!(read(&fields), Err(ReadError::Invalid));
        for invalid in [json!(false), json!(null), json!("true"), json!(1)] {
            fields["compact_api"] = invalid;
            assert_eq!(read(&fields), Err(ReadError::Invalid));
        }
    }

    #[test]
    fn v4_requires_a_boolean_transparency_override_that_older_formats_reject() {
        let bytes = encode(&consented()).unwrap();
        let mut fields: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let read = |fields: &serde_json::Value| decode(&serde_json::to_vec(fields).unwrap());
        fields["version"] = json!(4);
        assert_eq!(read(&fields), Err(ReadError::Invalid));
        for invalid in [json!(null), json!("off"), json!(0)] {
            fields["transparency"] = invalid;
            assert_eq!(read(&fields), Err(ReadError::Invalid));
        }
        fields["transparency"] = json!(true);
        for version in [1, 2, 3] {
            fields["version"] = json!(version);
            if version == 2 {
                fields["animations"] = json!(false);
            }
            assert_eq!(read(&fields), Err(ReadError::Invalid));
        }
    }

    #[test]
    fn only_a_well_formed_percentage_can_fall_back_to_default_size() {
        let prefs = consented();
        let mut fields: serde_json::Value =
            serde_json::from_slice(&encode(&prefs).unwrap()).unwrap();
        let read = |fields: &serde_json::Value| decode(&serde_json::to_vec(fields).unwrap());
        fields["version"] = json!(3);
        assert_eq!(read(&fields).unwrap(), prefs);
        for percent in [-1, 0, 79, 85, 100, 121, 500] {
            fields["widget_scale"] = json!(percent);
            assert_eq!(read(&fields).unwrap(), prefs);
        }
        for invalid in [json!(null), json!("80"), json!(true), json!(90.5)] {
            fields["widget_scale"] = invalid;
            assert_eq!(read(&fields), Err(ReadError::Invalid));
        }
        fields["widget_scale"] = json!(80);
        fields["version"] = json!(1);
        assert_eq!(read(&fields), Err(ReadError::Invalid));
        fields["version"] = json!(2);
        fields["animations"] = json!(true);
        assert_eq!(read(&fields), Err(ReadError::Invalid));
    }

    #[test]
    fn v1_forbids_and_v2_requires_a_boolean_animation_override() {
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
                    compact_api: false,
                    animations: EffectMode::System,
                    transparency: EffectMode::System,
                    widget_scale: WidgetScale::default(),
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
            decode(br#"{"version":6,"new_field":1}"#),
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
        assert_eq!(decode(b"[6]"), Err(ReadError::Invalid));
        assert_eq!(decode(b"[6,null,null,null]"), Err(ReadError::Invalid));
        assert_eq!(
            decode(br#"{"version":6,"anchor":[],"account":false}"#),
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
