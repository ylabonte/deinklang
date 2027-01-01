//! The microphones Windows knows ("capture endpoints") and what is
//! registered as their effects.

use std::io;

use deinklang_windows::identity::{CLSID, guid_string};

use crate::names::{self, pid};
use crate::registry::{Registry, Value, same_name};

/// Stands in the list for the name of a microphone that Windows does not tell.
pub const NO_NAME: &str = "(no name)";

/// Whether an endpoint can be used right now. The numbers are the
/// `DEVICE_STATE_*` flags of `mmdeviceapi.h`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Active,
    Disabled,
    NotPresent,
    Unplugged,
}

impl Presence {
    pub fn from_state(state: u32) -> Self {
        match state {
            1 => Self::Active,
            2 => Self::Disabled,
            8 => Self::Unplugged,
            _ => Self::NotPresent,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Disabled => "disabled",
            Self::NotPresent => "not present",
            Self::Unplugged => "unplugged",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// What the audio API calls the endpoint, such as
    /// `{0.0.1.00000000}.{6b4e9d1c-...}`.
    pub id: String,
    /// What to show to the user.
    pub name: String,
    pub presence: Presence,
}

impl Endpoint {
    /// The GUID in braces that names the endpoint's registry key: the last
    /// part of its identifier. (The identifier's format is not documented,
    /// but every installer read for this relies on it, and so does the
    /// registry layout itself.)
    pub fn guid(&self) -> &str {
        self.id.rsplit('.').next().unwrap_or_default()
    }
}

/// Whether `text` is a GUID the way the registry spells it: in braces,
/// hexadecimal digits in groups of 8, 4, 4, 4 and 12.
pub fn is_guid(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 38
        && bytes[0] == b'{'
        && bytes[37] == b'}'
        && bytes[1..37].iter().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// Whether the registry has the key of the endpoint `guid` the way Windows
/// makes it: named by the GUID, with the key `Properties` below it, which
/// holds the endpoint's name and format (Equalizer APO's
/// `DeviceAPOInfo.cpp` and Somike's `endpoint_id.cpp` read it there).
///
/// That the last part of an endpoint's identifier names its key is not
/// documented. If it ever does not, there is nothing to attach to, and
/// creating `FxProperties` would create a stray endpoint key above it.
pub fn is_registered(registry: &dyn Registry, guid: &str) -> io::Result<bool> {
    let key = format!(r"{}\{guid}", names::CAPTURE);
    Ok(is_guid(guid)
        && registry.key_exists(&key)?
        && registry.key_exists(&format!(r"{key}\Properties"))?)
}

/// Why no endpoint could be chosen; the reason is for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unselected {
    /// None matches, or more than one.
    Unknown(String),
    /// There is one, but it is unplugged or switched off.
    NotActive(String),
}

/// The endpoint the user means by `wanted`, if it is active: its number in
/// the list (from 1), its GUID, or a part of its name that no other endpoint
/// shares.
pub fn select<'a>(endpoints: &'a [Endpoint], wanted: &str) -> Result<&'a Endpoint, Unselected> {
    let found = find(endpoints, wanted)?;
    if found.presence != Presence::Active {
        return Err(Unselected::NotActive(format!(
            "{} is {}; the effect can only be attached to, and tested on, an active microphone.",
            found.name,
            found.presence.label()
        )));
    }
    Ok(found)
}

/// The same, active or not.
pub fn find<'a>(endpoints: &'a [Endpoint], wanted: &str) -> Result<&'a Endpoint, Unselected> {
    let wanted = wanted.trim();
    let by_number = wanted
        .parse::<usize>()
        .ok()
        .and_then(|number| endpoints.get(number.checked_sub(1)?));
    let bare = wanted.trim_start_matches('{').trim_end_matches('}');
    let by_guid = endpoints.iter().find(|endpoint| {
        let guid = endpoint.guid();
        !bare.is_empty() && guid.len() > 2 && same_name(&guid[1..guid.len() - 1], bare)
    });

    if let Some(endpoint) = by_number.or(by_guid) {
        return Ok(endpoint);
    }
    let lower = wanted.to_lowercase();
    let mut matches = endpoints
        .iter()
        .filter(|endpoint| !lower.is_empty() && endpoint.name.to_lowercase().contains(&lower));
    match (matches.next(), matches.next()) {
        (Some(only), None) => Ok(only),
        (None, _) => Err(Unselected::Unknown(format!(
            "No microphone matches \"{wanted}\"; `list` shows the ones there are."
        ))),
        (Some(_), Some(_)) => Err(Unselected::Unknown(format!(
            "\"{wanted}\" matches more than one microphone; use the number or the GUID from \
             `list`."
        ))),
    }
}

/// The values that each name an effect, or a list of them.
const EFFECTS: [u32; 8] = [
    pid::PRE_MIX,
    pid::POST_MIX,
    pid::STREAM,
    pid::MODE,
    pid::ENDPOINT,
    pid::COMPOSITE_STREAM,
    pid::COMPOSITE_MODE,
    pid::COMPOSITE_ENDPOINT,
];

/// What an endpoint's `FxProperties` key holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FxState {
    /// Whether the key is there at all. Drivers that register no effects
    /// (the generic USB audio driver, for one) leave it out.
    pub exists: bool,
    pub values: Vec<(String, Value)>,
}

/// See [`FxState::before_the_mix`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BeforeTheMix {
    any: bool,
    /// The effects of the single streams.
    streams: [Option<Value>; 2],
    /// The others: the legacy one, and those of a mode.
    others: [Option<Value>; 3],
    off: bool,
}

impl BeforeTheMix {
    /// With "audio enhancements" switched off.
    pub fn switched_off() -> Self {
        Self {
            off: true,
            ..Self::default()
        }
    }

    /// Whether what Windows worked out with the one was seen to be good for the
    /// other as well: where Deinklang's was the mode effect or the legacy one,
    /// in the place of the driver's, all of it outlived the swap both ways.
    pub fn serves(&self, other: &Self) -> bool {
        let ours = |state: &Self| {
            let classes = state.others.iter().flatten().filter_map(Value::as_string);
            classes.into_iter().any(|class| is_ours(&class))
        };
        (self.any, &self.streams, self.off) == (other.any, &other.streams, other.off)
            && (self.others == other.others || ours(self) || ours(other))
    }
}

impl FxState {
    pub fn read(registry: &dyn Registry, guid: &str) -> io::Result<Self> {
        let key = names::fx_key(guid);
        Ok(Self {
            exists: registry.key_exists(&key)?,
            values: registry.values(&key)?,
        })
    }

    pub fn get(&self, name: &str) -> Option<&Value> {
        self.values
            .iter()
            .find(|(existing, _)| same_name(existing, name))
            .map(|(_, value)| value)
    }

    /// Whether "audio enhancements" are switched off for the endpoint. Most
    /// slots then run no effect ([`names::DISABLE_EFFECTS`]).
    pub fn effects_disabled(&self) -> bool {
        self.get(names::DISABLE_EFFECTS)
            .is_some_and(|value| value.as_dword() != Some(0))
    }

    /// Whether Deinklang's effect is on the endpoint, in whichever slot.
    pub fn names_ours(&self) -> bool {
        self.values
            .iter()
            .filter_map(|(_, value)| value.as_string())
            .any(|class| is_ours(&class))
    }

    /// Whether an effect of the kind introduced with Windows 8.1 (stream,
    /// mode or endpoint effect, single or as a list) is registered. If one
    /// is, Windows ignores the two legacy slots.
    pub fn has_modern_effects(&self) -> bool {
        [
            pid::STREAM,
            pid::MODE,
            pid::ENDPOINT,
            pid::COMPOSITE_STREAM,
            pid::COMPOSITE_MODE,
            pid::COMPOSITE_ENDPOINT,
        ]
        .into_iter()
        .any(|pid| self.get(&names::fx(pid)).is_some())
    }

    /// What decides whether the formats Windows has worked out for the
    /// microphone still fit when the audio services start, as far as the
    /// trials on Windows showed ([`crate::formats`]): the effects that run
    /// before the endpoint's own, and whether there is any effect at all. While
    /// "audio enhancements" are switched off, none counts, whatever is
    /// registered. States of which this is the same are the same to it; it may
    /// differ where Windows would not mind.
    pub fn before_the_mix(&self) -> BeforeTheMix {
        if self.effects_disabled() {
            return BeforeTheMix::switched_off();
        }
        let one = |pid| self.get(&names::fx(pid)).cloned();
        BeforeTheMix {
            any: EFFECTS.into_iter().any(|pid| one(pid).is_some()),
            streams: [pid::STREAM, pid::COMPOSITE_STREAM].map(one),
            others: [
                one(pid::PRE_MIX).filter(|_| !self.has_modern_effects()),
                one(pid::MODE),
                one(pid::COMPOSITE_MODE),
            ],
            off: false,
        }
    }

    /// Whether an effect that is not Deinklang's runs on the endpoint, unless
    /// "audio enhancements" are switched off. Only that can keep Windows from
    /// working out the formats anew.
    pub fn has_others(&self) -> bool {
        let theirs = |value: &Value| value.as_string().is_none_or(|class| !is_ours(&class));
        let ignored: &[u32] = if self.has_modern_effects() {
            &[pid::PRE_MIX, pid::POST_MIX]
        } else {
            &[]
        };
        let mut heeded = EFFECTS.into_iter().filter(|pid| !ignored.contains(pid));
        heeded.any(|pid| self.get(&names::fx(pid)).is_some_and(theirs))
    }

    /// The same, with the switch.
    pub fn others_run(&self) -> bool {
        !self.effects_disabled() && self.has_others()
    }

    /// How `later` differs from this state, one line each; nothing if the
    /// key holds what it held.
    pub fn differences(&self, later: &Self) -> Vec<String> {
        let mut lines = Vec::new();
        match (self.exists, later.exists) {
            (false, true) => lines.push("the key FxProperties is there now".to_owned()),
            (true, false) => lines.push("the key FxProperties is gone".to_owned()),
            _ => {}
        }
        let shown = |value: Option<&Value>| match value {
            None => "not there".to_owned(),
            Some(value) => {
                if let Some(text) = value.as_string() {
                    format!("\"{text}\"")
                } else if let Some(number) = value.as_dword() {
                    number.to_string()
                } else if let Some(entries) = value.as_strings() {
                    format!("[{}]", entries.join(", "))
                } else {
                    format!("{} bytes of type {}", value.data.len(), value.kind)
                }
            }
        };
        for (name, before) in &self.values {
            let after = later.get(name);
            if after != Some(before) {
                lines.push(format!(
                    "{name} was {}, is {}",
                    shown(Some(before)),
                    shown(after)
                ));
            }
        }
        for (name, after) in &later.values {
            if self.get(name).is_none() {
                lines.push(format!("{name} was not there, is {}", shown(Some(after))));
            }
        }
        lines
    }

    /// The effect-related values in words, one line each.
    pub fn describe(&self) -> Vec<String> {
        if !self.exists {
            return vec!["no effects (the driver registers none: no FxProperties key)".to_owned()];
        }
        let class = |text: String| {
            if is_ours(&text) {
                format!("{text} (Deinklang)")
            } else {
                text
            }
        };
        let mut lines = Vec::new();
        for (pid, label) in [
            (pid::PRE_MIX, "legacy pre-mix effect (LFX)"),
            (pid::POST_MIX, "legacy post-mix effect (GFX)"),
            (pid::STREAM, "stream effect (SFX)"),
            (pid::MODE, "mode effect (MFX)"),
            (pid::ENDPOINT, "endpoint effect (EFX)"),
        ] {
            if let Some(value) = self.get(&names::fx(pid)) {
                let text = value
                    .as_string()
                    .map_or_else(|| "(not a string)".to_owned(), class);
                lines.push(format!("{label}: {text}"));
            }
        }
        for (pid, label) in [
            (pid::COMPOSITE_STREAM, "stream effects, as a list"),
            (pid::COMPOSITE_MODE, "mode effects, as a list"),
            (pid::COMPOSITE_ENDPOINT, "endpoint effects, as a list"),
        ] {
            if let Some(value) = self.get(&names::fx(pid)) {
                let entries = value.as_strings().unwrap_or_default();
                lines.push(format!("{label}: {}", entries.join(", ")));
            }
        }
        for (pid, label) in [
            (pid::STREAM, "modes with stream effects"),
            (pid::MODE, "modes with mode effects"),
            (pid::ENDPOINT, "modes with endpoint effects"),
        ] {
            if let Some(value) = self.get(&names::modes(pid)) {
                let entries = value.as_strings().unwrap_or_default();
                let named: Vec<&str> = entries.iter().map(|mode| names::mode_name(mode)).collect();
                lines.push(format!("{label}: {}", named.join(", ")));
            }
        }
        if lines.is_empty() {
            lines.push("no effects".to_owned());
        }
        if self.effects_disabled() {
            lines.push("audio enhancements are switched off".to_owned());
        }
        lines
    }
}

/// Whether a class identifier from the registry is the processing object's.
pub fn is_ours(class: &str) -> bool {
    same_name(class.trim(), &guid_string(CLSID))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::registry::memory::MemoryRegistry;

    pub const GUID: &str = "{6b4e9d1c-0001-4a5b-8c7d-112233445566}";

    pub fn endpoint(number: u32, name: &str, presence: Presence) -> Endpoint {
        Endpoint {
            id: format!("{{0.0.1.00000000}}.{{6b4e9d1c-000{number}-4a5b-8c7d-112233445566}}"),
            name: name.to_owned(),
            presence,
        }
    }

    fn three() -> Vec<Endpoint> {
        vec![
            endpoint(1, "Microphone (Scarlett 2i2 USB)", Presence::Active),
            endpoint(2, "Headset Microphone (A50)", Presence::Active),
            endpoint(3, "Line (Scarlett 2i2 USB)", Presence::Unplugged),
        ]
    }

    #[test]
    fn what_was_worked_out_for_the_drivers_effect_serves_ours_in_its_place_and_back() {
        let state = |values: &[(&str, Value)]| {
            let registry = MemoryRegistry::default().with(&names::fx_key(GUID), values);
            FxState::read(&registry, GUID).unwrap().before_the_mix()
        };
        let one = |pid, class: &str| state(&[(&*names::fx(pid), Value::string(class))]);
        let ours = "{00FC2DDE-A6EB-4EA6-AD32-98820846177C}";
        let driver = one(pid::MODE, "{driver mfx}");
        for pid in [pid::MODE, pid::PRE_MIX] {
            assert!(driver.serves(&one(pid, ours)));
            assert!(one(pid, ours).serves(&driver));
        }
        assert!(!driver.serves(&one(pid::MODE, "{another mfx}")));
        assert!(!driver.serves(&one(pid::STREAM, ours)));
        // While they are switched off it does not matter which they are.
        let off = |class| {
            state(&[
                (&*names::fx(pid::STREAM), Value::string(class)),
                (names::DISABLE_EFFECTS, Value::dword(1)),
            ])
        };
        assert_eq!(off(ours), off("{driver sfx}"));
        assert_eq!(off(ours), BeforeTheMix::switched_off());
        assert!(!off(ours).serves(&driver) && !driver.serves(&off(ours)));
    }

    #[test]
    fn the_registry_key_is_named_by_the_last_part_of_the_identifier() {
        assert_eq!(three()[0].guid(), GUID);
        let odd = Endpoint {
            id: "something".to_owned(),
            ..three()[0].clone()
        };
        assert_eq!(odd.guid(), "something");
    }

    #[test]
    fn a_guid_is_told_from_anything_else() {
        assert!(is_guid(GUID));
        assert!(is_guid("{6B4E9D1C-0001-4A5B-8C7D-112233445566}"));
        for other in [
            "",
            "something",
            "6b4e9d1c-0001-4a5b-8c7d-112233445566",
            "{6b4e9d1c-0001-4a5b-8c7d-11223344556}",
            "{6b4e9d1c-0001-4a5b-8c7d-1122334455667}",
            "{6b4e9d1c+0001-4a5b-8c7d-112233445566}",
            "{6b4e9d1c-0001-4a5b-8c7d-11223344556g}",
            r"{6b4e9d1c-0001-4a5b-8c7d-1122334455\..}",
            "{6b4e9d1c-0001-4a5b-8c7d-11223344556ö}",
        ] {
            assert!(!is_guid(other), "{other}");
        }
    }

    #[test]
    fn an_endpoint_is_only_there_with_the_key_windows_makes_for_it() {
        let key = format!(r"{}\{GUID}", names::CAPTURE);
        let bare = MemoryRegistry::default().with(names::CAPTURE, &[]);
        assert!(!is_registered(&bare, GUID).unwrap());
        // The key alone, as creating `FxProperties` would leave it.
        let stray = bare.clone().with(&names::fx_key(GUID), &[]);
        assert!(!is_registered(&stray, GUID).unwrap());
        let real = bare.with(&format!(r"{key}\Properties"), &[]);
        assert!(is_registered(&real, GUID).unwrap());
        assert!(is_registered(&real, &GUID.to_uppercase()).unwrap());
        assert!(!is_registered(&real, "something").unwrap());
    }

    #[test]
    fn a_state_is_compared_with_a_later_one_value_by_value() {
        let binary = |data: &[u8]| Value {
            kind: 3,
            data: data.to_vec(),
        };
        let before = FxState {
            exists: true,
            values: vec![
                (names::fx(pid::STREAM), Value::string("{vendor}")),
                (names::DISABLE_EFFECTS.to_owned(), Value::dword(0)),
                (names::modes(pid::STREAM), Value::strings(&["{a}", "{b}"])),
                ("binary".to_owned(), binary(&[1, 2, 3])),
            ],
        };
        assert!(before.differences(&before).is_empty());
        // The order of the values and the case of their names say nothing.
        let mut shuffled = before.clone();
        shuffled.values.reverse();
        shuffled.values[0].0 = "BINARY".to_owned();
        assert!(before.differences(&shuffled).is_empty());

        let after = FxState {
            exists: true,
            values: vec![
                (names::fx(pid::STREAM), Value::string("{other}")),
                (names::DISABLE_EFFECTS.to_owned(), Value::dword(1)),
                ("binary".to_owned(), binary(&[1, 2])),
                ("new".to_owned(), Value::dword(7)),
            ],
        };
        assert_eq!(
            before.differences(&after),
            [
                format!(
                    r#"{} was "{{vendor}}", is "{{other}}""#,
                    names::fx(pid::STREAM)
                ),
                format!("{} was 0, is 1", names::DISABLE_EFFECTS),
                format!(
                    "{} was [{{a}}, {{b}}], is not there",
                    names::modes(pid::STREAM)
                ),
                "binary was 3 bytes of type 3, is 2 bytes of type 3".to_owned(),
                "new was not there, is 7".to_owned(),
            ]
        );

        let missing = FxState::default();
        assert_eq!(
            missing.differences(&FxState {
                exists: true,
                values: Vec::new(),
            }),
            ["the key FxProperties is there now"]
        );
        assert_eq!(
            before.differences(&missing)[0],
            "the key FxProperties is gone"
        );
    }

    #[test]
    fn a_microphone_is_chosen_by_number_guid_or_name() {
        let endpoints = three();
        assert_eq!(select(&endpoints, "2"), Ok(&endpoints[1]));
        assert_eq!(select(&endpoints, GUID), Ok(&endpoints[0]));
        assert_eq!(
            select(&endpoints, "6B4E9D1C-0002-4A5B-8C7D-112233445566"),
            Ok(&endpoints[1])
        );
        assert_eq!(select(&endpoints, " headset "), Ok(&endpoints[1]));
        assert_eq!(select(&endpoints, "MICROPHONE (scar"), Ok(&endpoints[0]));
    }

    #[test]
    fn a_choice_that_is_not_clear_is_refused() {
        let endpoints = three();
        for (wanted, reason) in [
            ("scarlett", "more than one"),
            ("microphone", "more than one"),
            ("webcam", "No microphone matches"),
            ("", "No microphone matches"),
            ("99", "No microphone matches"),
            ("4", "No microphone matches"),
            ("{}", "No microphone matches"),
        ] {
            let refused = select(&endpoints, wanted).unwrap_err();
            assert!(
                matches!(&refused, Unselected::Unknown(said) if said.contains(reason)),
                "{wanted}: {refused:?}"
            );
        }
        // Found, but nothing to attach to.
        for wanted in ["3", "line"] {
            let refused = select(&endpoints, wanted).unwrap_err();
            assert!(
                matches!(&refused, Unselected::NotActive(said) if said.contains("is unplugged")),
                "{wanted}: {refused:?}"
            );
        }
        assert!(select(&[], "1").is_err());
    }

    #[test]
    fn device_states_have_names() {
        for (state, presence, label) in [
            (1, Presence::Active, "active"),
            (2, Presence::Disabled, "disabled"),
            (4, Presence::NotPresent, "not present"),
            (8, Presence::Unplugged, "unplugged"),
            (0, Presence::NotPresent, "not present"),
        ] {
            assert_eq!(Presence::from_state(state), presence);
            assert_eq!(presence.label(), label);
        }
    }

    #[test]
    fn an_endpoint_without_the_key_has_no_effects() {
        let registry = MemoryRegistry::default();
        let state = FxState::read(&registry, GUID).unwrap();
        assert_eq!(state, FxState::default());
        assert!(!state.has_modern_effects());
        assert!(!state.effects_disabled());
        assert_eq!(
            state.describe(),
            ["no effects (the driver registers none: no FxProperties key)"]
        );

        let registry = MemoryRegistry::default().with(&names::fx_key(GUID), &[]);
        let state = FxState::read(&registry, GUID).unwrap();
        assert!(state.exists);
        assert_eq!(state.describe(), ["no effects"]);
    }

    #[test]
    fn registered_effects_are_listed_in_words() {
        let ours = guid_string(CLSID).to_lowercase();
        let registry = MemoryRegistry::default().with(
            &names::fx_key(GUID),
            &[
                // As a driver's INF writes it: upper case.
                (
                    "{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},5",
                    Value::string("{vendor}"),
                ),
                (&names::fx(pid::ENDPOINT), Value::string(&ours)),
                (&names::fx(pid::PRE_MIX), Value::dword(3)),
                (
                    &names::fx(pid::COMPOSITE_MODE),
                    Value::strings(&["{a}", "{b}"]),
                ),
                (
                    &names::modes(pid::STREAM),
                    Value::strings(&[names::MODE_DEFAULT, names::MODE_COMMUNICATIONS, "{x}"]),
                ),
                (names::DISABLE_EFFECTS, Value::dword(1)),
                ("{unrelated},3", Value::string("ignored")),
            ],
        );
        let state = FxState::read(&registry, GUID).unwrap();
        assert!(state.has_modern_effects());
        assert!(state.effects_disabled());
        assert_eq!(
            state.describe(),
            [
                "legacy pre-mix effect (LFX): (not a string)".to_owned(),
                "stream effect (SFX): {vendor}".to_owned(),
                format!("endpoint effect (EFX): {ours} (Deinklang)"),
                "mode effects, as a list: {a}, {b}".to_owned(),
                "modes with stream effects: Default, Communications, {x}".to_owned(),
                "audio enhancements are switched off".to_owned(),
            ]
        );
    }

    #[test]
    fn enhancements_count_as_on_unless_the_value_says_otherwise() {
        let state = |value: Value| FxState {
            exists: true,
            values: vec![(names::DISABLE_EFFECTS.to_owned(), value)],
        };
        assert!(!state(Value::dword(0)).effects_disabled());
        assert!(state(Value::dword(1)).effects_disabled());
        // Not the documented type: assume the worst.
        assert!(state(Value::string("1")).effects_disabled());
        // Legacy effects alone are not "modern".
        let legacy = FxState {
            exists: true,
            values: vec![(names::fx(pid::POST_MIX), Value::string("{gfx}"))],
        };
        assert!(!legacy.has_modern_effects());
    }
}
