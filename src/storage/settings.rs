//! Only explicit preferences and opaque permissions enter this versioned schema.

use serde::{Deserialize, Serialize};

use crate::app::preferences::ReadError;
use crate::app::presentation::Anchor;
use crate::app::{Binding, Preferences};
use crate::domain::period::Period;

const VERSION: u32 = 1;

#[derive(Deserialize)]
struct Header {
    version: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u32,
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
    let header: Header = serde_json::from_slice(bytes).map_err(|_| ReadError::Invalid)?;
    if header.version > VERSION {
        return Err(ReadError::Newer);
    }

    let stored: Settings = serde_json::from_slice(bytes).map_err(|_| ReadError::Invalid)?;
    if stored.version != VERSION || !stored.valid() {
        return Err(ReadError::Invalid);
    }

    Ok(Preferences {
        tray_only: stored.tray_only,
        quiet: stored.quiet,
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
    let stored = Settings {
        version: VERSION,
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
            decode(br#"{"version":2,"new_field":1}"#),
            Err(ReadError::Newer)
        );
        assert_eq!(
            decode(br#"{"version":1,"version":1}"#),
            Err(ReadError::Invalid)
        );
        assert_eq!(decode(&bytes[..bytes.len() - 1]), Err(ReadError::Invalid));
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
