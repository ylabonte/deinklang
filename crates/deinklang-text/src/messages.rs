//! The table of texts.
//!
//! Every message stands here once, with its wording in every language side
//! by side. What a message is filled in with is a part of it: each
//! placeholder has a name and a type, and the caller hands over values,
//! not words. The compiler checks all of it. A message without a wording
//! in one language does not build, and neither does a wording that names a
//! placeholder the message does not have, or leaves one out.
//!
//! The wording addresses the user directly and informally, in German with
//! "du". Names of controls are the words on audio gear.
//!
//! Between a number and its unit, or what it counts, stands a no-break
//! space (`\u{a0}`) in the texts of the window, which wraps its texts. What
//! is printed on a terminal keeps the ordinary space that programs reading
//! along expect.

use crate::Language;
use crate::numbers::{Amount, Column, OrList, Shown};

/// Declares [`Message`] and its wordings. To add a language, add it to
/// [`Language`]: the compiler then asks for its wording here, in the
/// pattern and in every message.
macro_rules! messages {
    ($(
        $(#[$about:meta])*
        $name:ident $({ $($field:ident: $type:ty),+ $(,)? })? => {
            en: $en:literal,
            de: $de:literal $(,)?
        }
    )+) => {
        /// Everything Deinklang can say, with what it is filled in with.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub enum Message<'a> {
            $(
                $(#[$about])*
                $name $({ $($field: $type),+ })?,
            )+
        }

        impl Message<'_> {
            /// The message in the words of `language`. For a `proof`
            /// (see [`crate::proof`]) the words it is filled in with step
            /// outside the marks the caller puts around it.
            pub(crate) fn text(&self, language: Language, proof: bool) -> String {
                let filled = |value: &dyn Shown| {
                    if proof {
                        value.proven(language)
                    } else {
                        value.shown(language)
                    }
                };
                match self {
                    $(
                        Self::$name $({ $($field),+ })? => match language {
                            Language::En => format!(
                                $en $($(, $field = filled($field))+)?
                            ),
                            Language::De => format!(
                                $de $($(, $field = filled($field))+)?
                            ),
                        },
                    )+
                }
            }
        }

        /// One of every message, filled in with something.
        #[cfg(test)]
        fn one_of_each() -> Vec<Message<'static>> {
            vec![$( Message::$name $({ $($field: tests::Sample::sample()),+ })?, )+]
        }
    };
}

messages! {
    // --- What other programs show ----------------------------------------

    /// The virtual microphone as voice chats list it. `program` is the
    /// program's name. Said in the language of the system and not in the
    /// one the window is set to: it stands in the lists of other programs.
    VirtualMicrophone { program: &'a str } => {
        en: "{program} Microphone",
        de: "{program} Mikrofon",
    }
    /// The stream that records from the real microphone, as sound tools
    /// list it. `microphone` is the name of the virtual microphone.
    CaptureStream { microphone: &'a str } => {
        en: "{microphone} (input)",
        de: "{microphone} (Eingang)",
    }

    // --- Top bar ---------------------------------------------------------

    /// The line next to the program's name.
    Tagline => {
        en: "Your microphone, polished for voice chats",
        de: "Dein Mikrofon, aufbereitet für Voice-Chats",
    }
    /// The button that opens the calibration.
    Calibrate => {
        en: "Calibrate",
        de: "Einmessen",
    }
    CalibrateHint => {
        en: "Measures the room and your voice and sets the levels to match.",
        de: "Misst Raum und Stimme und stellt die Pegel darauf ein.",
    }
    /// The entry of the microphone list that leaves the choice to the
    /// system.
    SystemDefault => {
        en: "System default",
        de: "Systemstandard",
    }
    /// A microphone that was chosen once and is not plugged in now.
    NotConnected { id: &'a str } => {
        en: "{id} (not connected)",
        de: "{id} (nicht verbunden)",
    }
    /// Names the microphone list, and the level display of the calibration.
    Microphone => {
        en: "Microphone",
        de: "Mikrofon",
    }
    /// Audio is flowing; `delay` is what the processing adds.
    StatusActive { delay: Amount } => {
        en: "Active · {delay}",
        de: "Aktiv · {delay}",
    }
    StatusConnecting => {
        en: "Connecting …",
        de: "Verbinde …",
    }
    /// A setup is at work on the microphone, whoever began it.
    StatusSettingUp => {
        en: "Being set up …",
        de: "Wird eingerichtet …",
    }
    StatusFailed => {
        en: "Error",
        de: "Fehler",
    }
    /// The window has no way to the sound of this system yet.
    StatusNoSoundYet => {
        en: "No sound yet",
        de: "Noch ohne Ton",
    }
    /// Shown on the status while audio is flowing. `microphone` is the name
    /// under which other programs list the virtual microphone.
    StatusHint { microphone: &'a str } => {
        en: "Select “{microphone}” as the microphone in your voice chat.\n\
             The number is the delay the processing adds; it depends on which \
             stages of the chain are switched on. The audio system adds one \
             block on top, typically\u{a0}5\u{a0}ms.",
        de: "Wähle im Voice-Chat „{microphone}“ als Mikrofon.\n\
             Die Zahl ist die Verzögerung durch die Bearbeitung; sie hängt \
             davon ab, welche Stufen der Kette eingeschaltet sind. Dazu \
             kommt ein Block des Audiosystems, typisch\u{a0}5\u{a0}ms.",
    }
    /// The microphone that is processed in place is set up, and nobody
    /// records from it.
    StatusReady => {
        en: "Ready",
        de: "Bereit",
    }
    /// No microphone has been set up for being processed in place.
    StatusNotSetUp => {
        en: "Not set up",
        de: "Nicht eingerichtet",
    }

    // The lines of the hint on the status where the real microphone is
    // processed in place, which only Windows does so far. `microphone` is
    // what the system calls it.

    /// While another program records.
    InPlaceForAll { microphone: &'a str } => {
        en: "“{microphone}” is processed for every program.",
        de: "„{microphone}“ wird für alle Programme bearbeitet.",
    }
    /// In its place where not every kind of recording was seen to go through
    /// the processing.
    InPlaceNotForAll { microphone: &'a str } => {
        en: "“{microphone}” is processed, but some programs ask Windows for \
             the untouched signal and may get it unprocessed. Chrome, Edge \
             and programs built on them can be among them.",
        de: "„{microphone}“ wird bearbeitet. Manche Programme verlangen von \
             Windows aber das unveränderte Signal und bekommen es womöglich \
             unbearbeitet. Dazu können Chrome, Edge und darauf aufbauende \
             Programme gehören.",
    }
    /// In place of both while the original is passed on.
    InPlaceOriginal { microphone: &'a str } => {
        en: "The original is on: other programs get “{microphone}” \
             unprocessed until you switch it off.",
        de: "Das Original ist aktiv: Andere Programme bekommen \
             „{microphone}“ unbearbeitet, bis du es ausschaltest.",
    }
    /// While no other program records. One of the three below follows.
    InPlaceReady { microphone: &'a str } => {
        en: "“{microphone}” is set up. No other program is recording right \
             now.",
        de: "„{microphone}“ ist eingerichtet. Gerade nimmt kein anderes \
             Programm auf.",
    }
    InPlaceReadyForAll => {
        en: "As soon as one does, your voice is processed.",
        de: "Sobald eines aufnimmt, wird deine Stimme bearbeitet.",
    }
    /// Where not every kind of recording was seen to go through the
    /// processing.
    InPlaceReadyNotForAll => {
        en: "As soon as one does, your voice is processed. Some programs ask \
             Windows for the untouched signal, though, and may get it \
             unprocessed. Chrome, Edge and programs built on them can be \
             among them.",
        de: "Sobald eines aufnimmt, wird deine Stimme bearbeitet. Manche \
             Programme verlangen von Windows aber das unveränderte Signal \
             und bekommen es womöglich unbearbeitet. Dazu können Chrome, \
             Edge und darauf aufbauende Programme gehören.",
    }
    /// While the original is passed on.
    InPlaceReadyOriginal => {
        en: "The original is on: one that does gets your voice unprocessed \
             until you switch it off.",
        de: "Das Original ist aktiv: Nimmt eines auf, bekommt es deine \
             Stimme unbearbeitet, bis du es ausschaltest.",
    }
    InPlaceKeep => {
        en: "Keep this microphone selected in your voice chat; you do not \
             need another one there.",
        de: "Lass dieses Mikrofon im Voice-Chat ausgewählt; ein anderes \
             brauchst du dort nicht.",
    }
    InPlaceDelay => {
        en: "The number is the delay the processing adds; it depends on which \
             stages of the chain are switched on.",
        de: "Die Zahl ist die Verzögerung durch die Bearbeitung; sie hängt \
             davon ab, welche Stufen der Kette eingeschaltet sind.",
    }
    /// On the name of that microphone, which can be too long for its place.
    InPlaceSetUpOn { name: &'a str, microphone: &'a str } => {
        en: "{name} is set up on “{microphone}”.",
        de: "{name} ist für „{microphone}“ eingerichtet.",
    }
    /// In the place of that name while there is none.
    InPlaceNone => {
        en: "None set up yet",
        de: "Noch keins eingerichtet",
    }
    /// Names the gear in the top bar, behind which the settings are.
    Settings => {
        en: "Settings",
        de: "Einstellungen",
    }
    /// Stands above the languages to choose from.
    LanguageSetting => {
        en: "Language",
        de: "Sprache",
    }
    /// The entry of the language list that leaves the choice to the
    /// system. `language` is what the system chooses, in that language's
    /// own words.
    SystemLanguage { language: &'a str } => {
        en: "System ({language})",
        de: "System ({language})",
    }
    /// The languages in the list: each in its own words, whoever reads.
    English => {
        en: "English",
        de: "English",
    }
    German => {
        en: "Deutsch",
        de: "Deutsch",
    }
    /// Stands above the two things that can happen then: the entries below,
    /// each with a sentence about what it means.
    OnCloseSetting => {
        en: "When the window closes",
        de: "Beim Schließen des Fensters",
    }
    OnCloseBackground => {
        en: "Keep running",
        de: "Weiterlaufen",
    }
    OnCloseBackgroundAbout => {
        en: "Your voice stays processed. The tray icon brings the window back.",
        de: "Deine Stimme wird weiter bearbeitet. Das Tray-Symbol holt das \
             Fenster zurück.",
    }
    OnCloseQuit => {
        en: "Quit",
        de: "Beenden",
    }
    OnCloseQuitVirtual => {
        en: "The virtual microphone disappears.",
        de: "Das virtuelle Mikrofon verschwindet.",
    }
    /// The same where the real microphone is processed.
    OnCloseQuitInPlace => {
        en: "Others hear your microphone unprocessed.",
        de: "Andere hören dein Mikrofon unbearbeitet.",
    }
    /// Shows the folder with the logs in the system's file manager.
    OpenLogFolder => {
        en: "Open log folder",
        de: "Protokollordner öffnen",
    }

    // --- Problems --------------------------------------------------------

    /// The microphone could not be opened, or the stream has ended.
    /// `reason` is one of the reasons below, or the audio system's words.
    NoSound { reason: &'a str } => {
        en: "No sound: {reason}",
        de: "Kein Ton: {reason}",
    }
    /// Shown in place of [`Self::NoSound`] on a system on which the window
    /// cannot work with the microphone yet. That is no fault, and nothing
    /// the user could do anything about.
    NoSoundYet => {
        en: "On this system the window cannot process sound yet. Have a look \
             around; what you set is saved.",
        de: "Auf diesem System kann das Fenster noch keinen Ton bearbeiten. \
             Sieh dich gern um; was du einstellst, wird gespeichert.",
    }
    /// The button next to [`Self::NoSound`].
    Reconnect => {
        en: "Reconnect",
        de: "Neu verbinden",
    }
    /// `name` is the program's name.
    AlreadyRunning { name: &'a str } => {
        en: "another instance of {name} is already running",
        de: "es läuft schon eine andere Instanz von {name}",
    }
    /// The program was started once more, and only one of a user's can do the
    /// processing.
    AlreadyOpen { name: &'a str } => {
        en: "{name} is already open.",
        de: "{name} ist schon geöffnet.",
    }
    AudioUnsupported => {
        en: "audio is not supported on this platform yet",
        de: "auf diesem System wird Audio noch nicht unterstützt",
    }
    AudioNoAnswer => {
        en: "the audio system did not answer in time",
        de: "das Audiosystem hat nicht rechtzeitig geantwortet",
    }
    /// `detail` is what the operating system said.
    AudioThreadNotStarted { detail: &'a str } => {
        en: "could not start the audio thread: {detail}",
        de: "der Audio-Thread ließ sich nicht starten: {detail}",
    }
    AudioThreadEnded => {
        en: "the audio thread ended unexpectedly",
        de: "der Audio-Thread hat sich unerwartet beendet",
    }
    AudioFormat => {
        en: "could not describe the audio format",
        de: "das Audioformat ließ sich nicht beschreiben",
    }

    // The card that the window shows in place of its controls while no
    // microphone has been set up for being processed in place. That is how
    // everybody starts, and no fault. `name` is the program's name, and `setup`
    // the file of the program that Windows asks about.

    SetUpTitle => {
        en: "Set up your microphone",
        de: "Richte dein Mikrofon ein",
    }
    SetUpAbout { name: &'a str } => {
        en: "{name} works directly on your microphone. You go on using it as \
             before; programs that record from it get the processed voice.",
        de: "{name} arbeitet direkt an deinem Mikrofon. Du benutzt es weiter \
             wie bisher; Programme, die davon aufnehmen, bekommen die \
             bearbeitete Stimme.",
    }
    /// Stands above the microphones to choose from.
    SetUpWhich => {
        en: "Which microphone?",
        de: "Welches Mikrofon?",
    }
    /// On the microphone that programs get which name none.
    SetUpDefault => {
        en: "Windows' default",
        de: "Standard in Windows",
    }
    /// The effect processes the first channel only.
    SetUpPick { name: &'a str } => {
        en: "Pick the one your voice chat uses. If the microphone is plugged \
             into an audio interface with several inputs, use input\u{a0}1: \
             {name} hears no other.",
        de: "Nimm das, das dein Voice-Chat benutzt. Steckt das Mikrofon in \
             einem Audio-Interface mit mehreren Eingängen, nimm \
             Eingang\u{a0}1: Einen anderen hört {name} nicht.",
    }
    SetUpBefore => {
        en: "Before you start",
        de: "Bevor es losgeht",
    }
    SetUpBeforeCalls => {
        en: "Leave voice chats and calls. All sound stops for a few seconds, \
             sometimes more than once.",
        de: "Verlass Voice-Chats und Anrufe. Aller Ton setzt für ein paar \
             Sekunden aus, manchmal mehrmals.",
    }
    SetUpBeforeAsking { name: &'a str, setup: &'a str } => {
        en: "Windows asks for permission for {setup} and names an unknown \
             publisher. That is expected, because {name} is not signed yet. \
             Choose Yes.",
        de: "Windows fragt um Erlaubnis für {setup} und nennt einen \
             unbekannten Herausgeber. Das ist richtig so, weil {name} noch \
             nicht signiert ist. Wähle Ja.",
    }
    SetUpBeforeTime => {
        en: "It usually takes less than a minute, or a few minutes if Windows \
             needs several tries. Programs with sound may have to be started \
             again afterwards.",
        de: "Es dauert meist keine Minute, oder ein paar Minuten, wenn Windows \
             mehrere Versuche braucht. Programme mit Ton musst du danach \
             vielleicht neu starten.",
    }
    /// The button, and the same after an attempt.
    SetUpStart => {
        en: "Set up",
        de: "Einrichten",
    }
    SetUpNoMicrophone => {
        en: "Windows shows no microphone. Connect one; it appears here by \
             itself.",
        de: "Windows zeigt kein Mikrofon. Schließ eines an; es erscheint hier \
             von selbst.",
    }
    /// In place of the choice where the program was started without the rest
    /// of its package, from inside the zip file for instance.
    SetUpUnpackTitle => {
        en: "Unpack the whole package first",
        de: "Entpacke zuerst das ganze Paket",
    }
    SetUpUnpack { name: &'a str, setup: &'a str } => {
        en: "{setup} is missing next to this program. Close this window, \
             unpack everything into one folder and start {name} from there.",
        de: "Neben diesem Programm fehlt {setup}. Schließ dieses Fenster, \
             entpacke alles in einen Ordner und starte {name} von dort.",
    }
    SetUpBlocksUnsigned { name: &'a str } => {
        en: "Smart App Control is on in Windows. It blocks unsigned programs, \
             and {name} is not signed, so this will probably not work.",
        de: "In Windows ist Smart App Control eingeschaltet. Es blockiert \
             Programme ohne Signatur, und {name} ist nicht signiert; das \
             Einrichten klappt so wahrscheinlich nicht.",
    }

    // The dialog around a job of the setup: what it asks first.

    /// What every job costs that stops the sound.
    AskPrice => {
        en: "Windows asks for permission first. Then all sound stops for a \
             few seconds, sometimes more than once: better not during a call. \
             It usually takes less than a minute, or a few minutes if Windows \
             needs several tries.",
        de: "Zuerst fragt Windows um Erlaubnis. Dann setzt aller Ton für ein \
             paar Sekunden aus, manchmal mehrmals: also besser nicht während \
             eines Gesprächs. Es dauert meist keine Minute, oder ein paar \
             Minuten, wenn Windows mehrere Versuche braucht.",
    }
    /// The same for a removal, which has nothing to try and to test.
    AskPriceRemoving => {
        en: "Windows asks for permission first. Then all sound stops for a \
             moment, sometimes more than once: better not during a call.",
        de: "Zuerst fragt Windows um Erlaubnis. Dann setzt aller Ton kurz aus, \
             manchmal mehrmals: also besser nicht während eines Gesprächs.",
    }
    AskInACall => {
        en: "A program is recording from this microphone right now. If you \
             are in a call, it will be interrupted.",
        de: "Gerade nimmt ein Programm von diesem Mikrofon auf. Falls du in \
             einem Gespräch bist, wird es unterbrochen.",
    }
    /// The same where nobody can tell whether a program is recording: not
    /// while the effect on the microphone is out of order.
    AskIfInACall => {
        en: "If you are in a call right now, it will be interrupted.",
        de: "Falls du gerade in einem Gespräch bist, wird es unterbrochen.",
    }
    Update => {
        en: "Update",
        de: "Aktualisieren",
    }
    AskUpdateTitle { name: &'a str } => {
        en: "Update {name} on the microphone",
        de: "{name} am Mikrofon aktualisieren",
    }
    /// The one before is not promised: it can go as well, if Windows cannot load
    /// it or its library is gone.
    AskUpdate { name: &'a str, microphone: &'a str } => {
        en: "Another version of {name} is on “{microphone}”. This program puts \
             its own in its place; your settings are kept. If that does not \
             run, the setup tries to bring the previous one back.",
        de: "An „{microphone}“ ist eine andere Version von {name}. Dieses \
             Programm setzt seine eigene an ihre Stelle; deine Einstellungen \
             bleiben. Läuft sie nicht, versucht das Setup, die bisherige \
             zurückzuholen.",
    }
    AskRepairTitle { name: &'a str } => {
        en: "Repair {name} on the microphone",
        de: "{name} am Mikrofon reparieren",
    }
    /// It names the microphone: after a move that was broken off, that need not
    /// be the one the user had before.
    AskRepair { name: &'a str, microphone: &'a str } => {
        en: "{name} is set up anew on “{microphone}”; your settings are kept.",
        de: "{name} wird auf „{microphone}“ neu eingerichtet; deine \
             Einstellungen bleiben.",
    }
    /// For a repair as for an update, whether they are off or not: most states
    /// do not tell.
    AskSwitchesOn => {
        en: "If audio enhancements are off for this microphone, this switches \
             them on, and with them the effects of the sound card's driver.",
        de: "Sind die Audioverbesserungen dieses Mikrofons aus, werden sie \
             dabei eingeschaltet, und mit ihnen die Effekte des \
             Soundkartentreibers.",
    }
    /// In place of the two above where they are seen to be off. Windows and the
    /// user leave the same mark, so neither is claimed.
    AskSwitchedOff { name: &'a str } => {
        en: "Audio enhancements are off for this microphone, and without them \
             Windows does not run {name}. Either somebody has switched them \
             off, or Windows has, because an effect kept failing to start. \
             {name} cannot tell which.",
        de: "Die Audioverbesserungen dieses Mikrofons sind aus, und ohne sie \
             führt Windows {name} nicht aus. Entweder hat sie jemand \
             ausgeschaltet, oder Windows selbst, weil ein Effekt immer wieder \
             nicht startete. {name} kann das nicht unterscheiden.",
    }
    /// The way by hand. Older versions of Windows have a switch there, and
    /// Windows 11 a list (Off, Device Default Effects, Voice Clarity). What a
    /// German Windows calls that entry is not known, so it is described and only
    /// the English name is quoted.
    AskSwitchOnByHand { name: &'a str } => {
        en: "You can switch them on yourself: open this microphone in the sound \
             settings. If there is a list, choose “Device Default Effects”; \
             {name} runs with no other entry. If they go off again, only a \
             repair is left.",
        de: "Du kannst sie selbst einschalten: Öffne in den \
             Soundeinstellungen dieses Mikrofon. Gibt es dort eine Liste, wähle \
             die Standardeffekte des Geräts (englisch „Device Default \
             Effects“); mit keinem anderen Eintrag läuft {name}. Gehen sie \
             wieder aus, bleibt nur die Reparatur.",
    }
    /// Where they are on and the effect does not run all the same. That another
    /// entry of the list is chosen cannot be told from a fault, and a repair
    /// leaves the choice as it is.
    AskOtherEntry { name: &'a str } => {
        en: "If the sound settings have a list of enhancements for this \
             microphone, “Device Default Effects” has to be chosen there: \
             {name} runs with no other entry, and repairing does not change \
             that.",
        de: "Gibt es für dieses Mikrofon in den Soundeinstellungen eine Liste \
             von Verbesserungen, müssen dort die Standardeffekte des Geräts \
             gewählt sein (englisch „Device Default Effects“): Mit keinem \
             anderen Eintrag läuft {name}, und die Reparatur ändert daran \
             nichts.",
    }
    AskRepairSwitchesOn { name: &'a str } => {
        en: "Repairing sets {name} up anew, keeps your settings and switches the \
             enhancements on, and with them the effects of the sound card's \
             driver. If they are off because one of those is broken, the \
             microphone can fall silent.",
        de: "Die Reparatur richtet {name} neu ein, behält deine Einstellungen \
             und schaltet die Verbesserungen ein, und mit ihnen die Effekte \
             des Soundkartentreibers. Sind sie aus, weil einer davon defekt \
             ist, kann das Mikrofon verstummen.",
    }
    Repair => {
        en: "Repair",
        de: "Reparieren",
    }
    /// The entry behind the gear.
    RemoveFromMicrophone => {
        en: "Remove from the microphone …",
        de: "Vom Mikrofon entfernen …",
    }
    /// Above the microphones the effect can be put on in place of the one it is
    /// on.
    AskMoveTitle => {
        en: "Use another microphone",
        de: "Anderes Mikrofon verwenden",
    }
    /// The one before is not promised, as with an update.
    AskMove { name: &'a str, microphone: &'a str } => {
        en: "{name} leaves “{microphone}” for the one you choose here; your \
             settings are kept. If that does not work, the setup tries to put \
             it back.",
        de: "{name} zieht von „{microphone}“ auf das Mikrofon um, das du hier \
             auswählst; deine Einstellungen bleiben. Klappt das nicht, \
             versucht das Setup, es zurückzuholen.",
    }
    /// In the place of these microphones, also if Windows does not say which
    /// there are.
    MoveNoOther => {
        en: "There is no other microphone to choose at the moment. Connect \
             one; it appears here by itself.",
        de: "Im Moment gibt es kein anderes Mikrofon zur Auswahl. Schließ \
             eines an; es erscheint hier von selbst.",
    }
    AskRemoveTitle { name: &'a str, microphone: &'a str } => {
        en: "Remove {name} from “{microphone}”?",
        de: "{name} von „{microphone}“ entfernen?",
    }
    AskRemove { name: &'a str } => {
        en: "Others then hear you unprocessed. Your settings are kept, so you \
             can set it up again. If {name} has allowed unsigned effects, \
             that is taken back.",
        de: "Andere hören dich dann unbearbeitet. Deine Einstellungen \
             bleiben, du kannst es also wieder einrichten. Hat {name} \
             unsignierte Effekte zugelassen, wird das zurückgenommen.",
    }
    Remove => {
        en: "Remove",
        de: "Entfernen",
    }

    // While the setup works. The titles also stand in the top bar.

    WorkingAttach => {
        en: "Setting up …",
        de: "Richte ein …",
    }
    WorkingRemove => {
        en: "Removing …",
        de: "Entferne …",
    }
    WorkingSound => {
        en: "Starting the sound …",
        de: "Starte den Ton …",
    }
    /// One that this window has not begun, and does not know the job of.
    WorkingForeign => {
        en: "A setup is at work",
        de: "Ein Setup arbeitet gerade",
    }
    /// On the page of a job of this window, whose microphone is known.
    WorkingOnMicrophone { microphone: &'a str } => {
        en: "“{microphone}” is being set up.",
        de: "„{microphone}“ wird eingerichtet.",
    }
    StageAsking => {
        en: "Waiting for your permission …",
        de: "Warte auf deine Erlaubnis …",
    }
    /// The question can open behind other windows, and then it waits for good.
    StageAskingWhere { setup: &'a str } => {
        en: "Windows asks whether {setup} may make changes. Choose Yes, or No \
             to cancel. If it wants a password, it needs that of an \
             administrator.",
        de: "Windows fragt, ob {setup} Änderungen vornehmen darf. Wähle Ja, \
             oder Nein zum Abbrechen. Will es ein Passwort, dann das eines \
             Administrators.",
    }
    StageAskingHidden => {
        en: "You see no question? It may be behind other windows: look for a \
             flashing symbol in the taskbar.",
        de: "Du siehst keine Frage? Vielleicht liegt sie hinter anderen \
             Fenstern: Such in der Taskleiste nach einem blinkenden Symbol.",
    }
    StageChecking => {
        en: "Checking the microphone …",
        de: "Prüfe das Mikrofon …",
    }
    /// The same where nothing is to be attached.
    StagePreparing => {
        en: "Preparing …",
        de: "Bereite alles vor …",
    }
    StageTrying { n: u32, of: u32 } => {
        en: "Trying way {n}\u{a0}of\u{a0}{of} …",
        de: "Probiere Weg {n}\u{a0}von\u{a0}{of} …",
    }
    StageTesting => {
        en: "Testing whether it works …",
        de: "Teste, ob es funktioniert …",
    }
    StagePuttingBack => {
        en: "Putting back what was changed …",
        de: "Nehme Änderungen zurück …",
    }
    WorkingOn => {
        en: "This cannot be stopped half-way. Leave the computer on and stay \
             signed in. You can close this window; the work goes on.",
        de: "Das lässt sich nicht mittendrin anhalten. Lass den Computer an \
             und bleib angemeldet. Dieses Fenster darfst du schließen, die \
             Arbeit läuft weiter.",
    }
    /// How long the setup has been at work, in seconds, and from a minute on
    /// in minutes and seconds.
    WorkingSeconds { seconds: u32 } => {
        en: "{seconds}\u{a0}s so far",
        de: "Seit {seconds}\u{a0}s",
    }
    WorkingMinutes { minutes: u32, seconds: u32 } => {
        en: "{minutes}\u{a0}min {seconds}\u{a0}s so far",
        de: "Seit {minutes}\u{a0}min {seconds}\u{a0}s",
    }
    WorkingLate => {
        en: "This is taking longer than usual.",
        de: "Es dauert länger als sonst.",
    }
    /// The same where a microphone is being set up, for which there are several
    /// ways to try.
    WorkingLateTrying => {
        en: "This is taking longer than usual. Windows may need several \
             tries; that can take a few minutes.",
        de: "Es dauert länger als sonst. Vielleicht braucht Windows mehrere \
             Versuche; das kann ein paar Minuten dauern.",
    }
    WorkingVeryLate { name: &'a str } => {
        en: "This is taking unusually long. If the sound stays away, restart \
             the computer; {name} then shows what is left to do.",
        de: "Es dauert ungewöhnlich lange. Bleibt der Ton weg, starte den \
             Computer neu; {name} zeigt dann, was noch zu tun ist.",
    }

    // The question whether to do without a signature, with its price.

    UnsignedEffects => {
        en: "Unsigned effects …",
        de: "Unsignierte Effekte …",
    }
    UnsignedTitle => {
        en: "Allow unsigned effects?",
        de: "Unsignierte Effekte zulassen?",
    }
    UnsignedWhy { name: &'a str } => {
        en: "Windows did not run {name}, probably because it is not signed. \
             {name} can have Windows accept unsigned audio effects. It may \
             not help.",
        de: "Windows hat {name} nicht ausgeführt, wahrscheinlich weil es \
             nicht signiert ist. {name} kann Windows dazu bringen, \
             unsignierte Audioeffekte zuzulassen. Es kann sein, dass es \
             nicht hilft.",
    }
    /// After a setup that began no further way because of the time.
    UnsignedNotEveryWay => {
        en: "Not every way was tried, because it took too long.",
        de: "Nicht jeder Weg wurde probiert, weil es zu lange gedauert hat.",
    }
    UnsignedPrice => {
        en: "This applies to the whole computer, for every user and also for \
             effects of other programs. Some copy-protected films or music \
             may then refuse to play.",
        de: "Das gilt für den ganzen Computer, für alle Benutzer und auch für \
             Effekte anderer Programme. Manche kopiergeschützten Filme oder \
             Musikstücke spielen dann vielleicht nicht.",
    }
    UnsignedUndo { name: &'a str } => {
        en: "Removing {name} takes it back.",
        de: "Entfernst du {name}, wird es zurückgenommen.",
    }
    UnsignedNext => {
        en: "If you allow it, Windows asks for permission once more. Then all \
             sound stops again for a few seconds, sometimes more than once: \
             better not during a call. It can take a few minutes.",
        de: "Wenn du es zulässt, fragt Windows noch einmal um Erlaubnis. Dann \
             setzt aller Ton wieder für ein paar Sekunden aus, manchmal \
             mehrmals: also besser nicht während eines Gesprächs. Es kann ein \
             paar Minuten dauern.",
    }
    UnsignedAllow => {
        en: "Allow and try again",
        de: "Zulassen und neu versuchen",
    }

    // What came of a job. None of these says that everything is as it was
    // before: what is in place is said from what the window sees afterwards.
    // That nothing was changed stands only where the setup refuses before its
    // first change.

    OverSetUp { microphone: &'a str } => {
        en: "“{microphone}” is set up",
        de: "„{microphone}“ ist eingerichtet",
    }
    OverSetUpBut => {
        en: "Set up, but something is in the way",
        de: "Eingerichtet, aber etwas steht noch im Weg",
    }
    OverNotSetUp => {
        en: "Setting up did not work",
        de: "Das Einrichten hat nicht geklappt",
    }
    OverNotRemoved => {
        en: "Removing did not work",
        de: "Das Entfernen hat nicht geklappt",
    }
    /// Where the sound is off as well, which the page says beside it.
    OverSetUpCutShort => {
        en: "Setting up was cut short",
        de: "Das Einrichten wurde unterbrochen",
    }
    OverRemovalCutShort => {
        en: "Removing was cut short",
        de: "Das Entfernen wurde unterbrochen",
    }
    OverSaySomething { name: &'a str } => {
        en: "Say something: the bar moves when {name} hears you. If it does \
             not, is the microphone in input\u{a0}1?",
        de: "Sag etwas: Der Balken bewegt sich, wenn {name} dich hört. Tut er \
             das nicht: Steckt das Mikrofon in Eingang\u{a0}1?",
    }
    OverCalibrate { name: &'a str } => {
        en: "Now calibrate {name} to your voice and your room.",
        de: "Miss {name} jetzt auf deine Stimme und deinen Raum ein.",
    }
    OverBackToTheCall => {
        en: "Then join your voice chat again. If nobody hears you there, \
             restart that program.",
        de: "Geh danach wieder in deinen Voice-Chat. Hört dich dort niemand, \
             starte das Programm neu.",
    }
    /// The same once the effect is on another microphone than before.
    OverMovedCall { microphone: &'a str } => {
        en: "Then choose “{microphone}” in your voice chat too; on the \
             previous one others hear you unprocessed. If nobody hears you, \
             restart that program.",
        de: "Wähle danach „{microphone}“ auch in deinem Voice-Chat aus; auf \
             dem bisherigen hören andere dich unbearbeitet. Hört dich \
             niemand, starte das Programm neu.",
    }
    /// The same after a repair. That can finish a move that was broken off, and
    /// then the voice chat is still on the microphone before. Whether it was one
    /// is not known, so this is right either way.
    OverRepairedCall { microphone: &'a str } => {
        en: "You can join your voice chat again. “{microphone}” has to be chosen \
             there; on another one others hear you unprocessed. If nobody hears \
             you, restart that program.",
        de: "Du kannst wieder in deinen Voice-Chat gehen. Dort muss \
             „{microphone}“ ausgewählt sein; auf einem anderen hören andere \
             dich unbearbeitet. Hört dich niemand, starte das Programm neu.",
    }
    /// The same as the one for a first set-up where nothing is to be done before
    /// it.
    OverBackToTheCallNow => {
        en: "You can join your voice chat again. If nobody hears you there, restart that \
             program.",
        de: "Du kannst wieder in deinen Voice-Chat gehen. Hört dich dort niemand, starte \
             das Programm neu.",
    }
    /// Closes the page that offers the calibration.
    Later => {
        en: "Later",
        de: "Später",
    }
    OverNotTested { microphone: &'a str } => {
        en: "“{microphone}” is set up, but it was not tested.",
        de: "„{microphone}“ ist eingerichtet, wurde aber nicht getestet.",
    }
    OverRemoved { name: &'a str } => {
        en: "{name} is off the microphone",
        de: "{name} ist vom Mikrofon entfernt",
    }
    OverRemovedAbout => {
        en: "Your settings are kept. If a program has no sound, restart it.",
        de: "Deine Einstellungen bleiben erhalten. Hat ein Programm keinen \
             Ton, starte es neu.",
    }
    OverSound => {
        en: "The sound runs again",
        de: "Der Ton läuft wieder",
    }
    OverNoSound => {
        en: "The sound did not start",
        de: "Der Ton ist nicht angelaufen",
    }
    OverAlreadyThere => {
        en: "Everything is in place already.",
        de: "Es ist schon alles eingerichtet.",
    }
    OverDeclined => {
        en: "Windows did not get your permission. Nothing was changed.",
        de: "Windows hat keine Erlaubnis bekommen. Es wurde nichts verändert.",
    }
    OverNothingLoaded { name: &'a str } => {
        en: "Windows did not run {name} on this microphone. The likely reason \
             is that {name} is not signed.",
        de: "Windows hat {name} an diesem Mikrofon nicht ausgeführt. \
             Wahrscheinlich liegt es daran, dass {name} nicht signiert ist.",
    }
    /// Follows the one above.
    OverBlocksUnsigned => {
        en: "Smart App Control is on in Windows, which blocks unsigned \
             programs.",
        de: "In Windows ist Smart App Control eingeschaltet, das Programme \
             ohne Signatur blockiert.",
    }
    OverNothingLoadedUnsigned { name: &'a str } => {
        en: "Windows does not run {name} on this microphone, even with \
             unsigned effects allowed.",
        de: "Windows führt {name} an diesem Mikrofon nicht aus, auch nicht \
             mit zugelassenen unsignierten Effekten.",
    }
    /// After an attempt with that consent, when nothing is installed. Somebody
    /// else can have set the switch, and then it stays.
    OverConsentTakenBack { name: &'a str } => {
        en: "If {name} had allowed unsigned effects, that is taken back.",
        de: "Hatte {name} unsignierte Effekte zugelassen, ist das wieder \
             zurückgenommen.",
    }
    OverShutsOut { name: &'a str } => {
        en: "{name} ran, but some programs could then no longer have recorded \
             from this microphone. So it was not kept.",
        de: "{name} lief, aber manche Programme hätten dann nicht mehr von \
             diesem Mikrofon aufnehmen können. Deshalb wurde es nicht \
             behalten.",
    }
    OverOutOfTime => {
        en: "It took too long, so not every way was tried.",
        de: "Es hat zu lange gedauert, deshalb wurde nicht jeder Weg \
             probiert.",
    }
    OverWentBack => {
        en: "The new setup did not work out, so the one from before is back.",
        de: "Die neue Einrichtung hat nicht geklappt, deshalb gilt wieder die \
             vorherige.",
    }
    OverMicrophoneUnavailable => {
        en: "The microphone could not be tested, so nothing new was kept on \
             it. Is it connected, and does another program have it to itself?",
        de: "Das Mikrofon ließ sich nicht testen, deshalb wurde nichts Neues \
             behalten. Ist es angeschlossen, und benutzt es kein anderes \
             Programm allein?",
    }
    OverMicrophoneDenied => {
        en: "Windows does not let the setup use the microphone. Nothing was \
             changed. Allow it for desktop apps in the privacy settings.",
        de: "Windows lässt das Setup nicht an das Mikrofon. Es wurde nichts \
             verändert. Erlaube es in den Datenschutzeinstellungen für \
             Desktop-Apps.",
    }
    OverNoSuchMicrophone => {
        en: "This microphone is not there any more. Nothing was changed.",
        de: "Dieses Mikrofon ist nicht mehr da. Es wurde nichts verändert.",
    }
    /// Right whether the page has a button for the repair or that was in vain.
    OverUndoIncomplete { name: &'a str } => {
        en: "Not everything could be put back, so {name} stays on the \
             microphone. If repairing does not help, restart the computer and \
             repair it then.",
        de: "Nicht alles ließ sich zurücknehmen, deshalb bleibt {name} am \
             Mikrofon. Hilft Reparieren nicht, starte den Computer neu und \
             repariere es dann.",
    }
    /// The same after a removal, which is what is then to be done once more.
    OverUndoIncompleteRemoving { name: &'a str } => {
        en: "Not everything could be put back, so {name} stays on the \
             microphone. If trying again does not help, restart the computer \
             and remove it then.",
        de: "Nicht alles ließ sich zurücknehmen, deshalb bleibt {name} am \
             Mikrofon. Hilft ein neuer Versuch nicht, starte den Computer neu \
             und entferne es dann.",
    }
    OverSoundNotStarted => {
        en: "Windows' sound is not running.",
        de: "Der Ton von Windows läuft nicht.",
    }
    OverSoundNotStartedAgain => {
        en: "It did not start again. Restart the computer.",
        de: "Er ist wieder nicht angelaufen. Starte den Computer neu.",
    }
    /// Follows the sentence that the sound is not running, where the setup that
    /// was to be started never ran.
    OverRestartForSound => {
        en: "Restarting the computer can bring the sound back.",
        de: "Ein Neustart des Computers kann den Ton zurückbringen.",
    }
    /// If the other one is still seen at work, its own page takes the place of
    /// this one.
    OverAlreadyWorking { name: &'a str } => {
        en: "Another setup of {name} was at work. Try again once it is done.",
        de: "Ein anderes Setup von {name} war gerade am Werk. Versuch es noch \
             einmal, sobald es fertig ist.",
    }
    OverNewerInstalled { name: &'a str } => {
        en: "A newer {name} is on this computer. Use that one, or remove it \
             first. Nothing was changed.",
        de: "Auf diesem Computer ist ein neueres {name}. Nimm dieses, oder \
             entferne es zuerst. Es wurde nichts verändert.",
    }
    OverPartMissing { name: &'a str } => {
        en: "A part of {name} is missing. Unpack the whole package into one \
             folder and start it from there. Nothing was changed.",
        de: "Ein Teil von {name} fehlt. Entpacke das ganze Paket in einen \
             Ordner und starte es von dort. Es wurde nichts verändert.",
    }
    OverBlocked => {
        en: "Windows did not let the setup start. Smart App Control, a virus \
             scanner or a rule of this computer can be the reason.",
        de: "Windows hat das Setup nicht starten lassen. Grund kann Smart App \
             Control, ein Virenscanner oder eine Regel dieses Computers sein.",
    }
    /// `log` is the name of the window's own log file.
    OverNotStarted { log: &'a str } => {
        en: "Windows did not start the setup. What it said is in {log}. \
             Nothing was changed.",
        de: "Windows hat das Setup nicht gestartet. Was es dazu gesagt hat, \
             steht in {log}. Es wurde nichts verändert.",
    }
    /// `log` is the name of the window's own log file.
    OverPlaceRefused { log: &'a str } => {
        en: "The setup cannot use its folder on this computer. What is in the \
             way is in {log}. Nothing was changed.",
        de: "Das Setup kann seinen Ordner auf diesem Computer nicht benutzen. \
             Was im Weg ist, steht in {log}. Es wurde nichts verändert.",
    }
    OverUnreadable => {
        en: "The record of what was set up cannot be read. Nothing was \
             changed.",
        de: "Die Aufzeichnung der Einrichtung ist nicht lesbar. Es wurde \
             nichts verändert.",
    }
    OverStopped => {
        en: "The setup ended before it was done.",
        de: "Das Setup wurde beendet, bevor es fertig war.",
    }
    OverFailed => {
        en: "The setup ran into a problem.",
        de: "Beim Setup ist ein Fehler aufgetreten.",
    }
    /// Only where the state shows that a removal has begun and got stuck.
    OverFailedRemoving { name: &'a str } => {
        en: "Not everything is put back yet. Is the microphone connected? \
             Then try again. If that does not help, restart the computer and \
             remove {name} then.",
        de: "Es ist noch nicht alles zurückgenommen. Ist das Mikrofon \
             angeschlossen? Dann versuch es noch einmal. Hilft das nicht, \
             starte den Computer neu und entferne {name} dann.",
    }
    OverRepeated => {
        en: "It came to the same twice. Restart the computer before you try \
             again.",
        de: "Es kam zweimal dasselbe heraus. Starte den Computer neu, bevor \
             du es noch einmal versuchst.",
    }
    /// Beside a button that opens the setup's folder. `log` is the file.
    OverWithTheFolder { log: &'a str } => {
        en: "{log} in the setup folder says more; add it when you report the \
             problem.",
        de: "Mehr steht in {log} im Setup-Ordner; häng die Datei an, wenn du \
             das Problem meldest.",
    }
    TryAgain => {
        en: "Try again",
        de: "Noch einmal",
    }
    ChooseMicrophone => {
        en: "Choose microphone",
        de: "Mikrofon wählen",
    }
    StartSound => {
        en: "Start sound",
        de: "Ton starten",
    }
    OpenSoundSettings => {
        en: "Sound settings",
        de: "Soundeinstellungen",
    }
    OpenPrivacySettings => {
        en: "Privacy settings",
        de: "Datenschutz",
    }
    OpenSetupFolder => {
        en: "Open setup folder",
        de: "Setup-Ordner öffnen",
    }

    // What is in place after a job, as the window sees it.

    NowLooking => {
        en: "Checking what is in place now …",
        de: "Sehe nach, was jetzt eingerichtet ist …",
    }
    NowOn { name: &'a str, microphone: &'a str } => {
        en: "{name} is on “{microphone}” now.",
        de: "{name} ist jetzt auf „{microphone}“.",
    }
    NowOnNone { name: &'a str } => {
        en: "{name} is on no microphone now; others hear you unprocessed.",
        de: "{name} ist jetzt auf keinem Mikrofon; andere hören dich \
             unbearbeitet.",
    }
    NowUnknown => {
        en: "It is not known yet what is in place; the window shows it as \
             soon as it is.",
        de: "Was jetzt eingerichtet ist, steht noch nicht fest; das Fenster \
             zeigt es, sobald es klar ist.",
    }

    /// That no microphone is set up, as a reason on a terminal.
    NoMicrophoneSetUp { setup: &'a str } => {
        en: "no microphone is set up yet; \"{setup} install\" does that",
        de: "es ist noch kein Mikrofon eingerichtet; das macht „{setup} \
             install“",
    }

    // What can be wrong with a microphone that is processed in place, which
    // only Windows does so far. Whole sentences that stand for themselves,
    // on the banner of the window and in what `status` prints. The banner
    // has one line, so they have to fit the smallest window. `name` is the
    // program's name. `setup` is the program that sets the microphone up. On a
    // terminal what helps is said by its commands; where the window has a button
    // for it, it says a sentence of its own, whose name ends in `Here`.

    /// If the one that is installed is newer, the setup says that it takes
    /// `--downgrade` as well.
    ProcessorOutdated { name: &'a str, setup: &'a str } => {
        en: "Another version of {name} is on this microphone, so some of what \
             you set may not work. Run {setup} install to replace it",
        de: "An diesem Mikrofon ist eine andere Version von {name}; womöglich \
             wirken nicht alle Einstellungen. Führe {setup} install aus, um \
             sie zu ersetzen",
    }
    /// The setup of this program would not replace it either.
    ProcessorNewer { name: &'a str, setup: &'a str } => {
        en: "A newer {name} is on this microphone, which your settings do \
             not reach. Use that one, or run {setup} uninstall to remove it",
        de: "Auf diesem Mikrofon ist ein neueres {name}; Einstellungen \
             wirken nicht. Nimm dieses, oder entferne es mit {setup} \
             uninstall",
    }
    /// What the setup's `status` says of it as well. Not `uninstall`: if an
    /// earlier installation was being replaced, that would cost it.
    ProcessorIncomplete { name: &'a str, setup: &'a str } => {
        en: "{name} is only partly set up on this microphone, so others may \
             hear you unprocessed. Run {setup} install: it finishes or undoes \
             that",
        de: "{name} ist an diesem Mikrofon nur teilweise eingerichtet; \
             andere hören dich womöglich unbearbeitet. Führe {setup} install \
             aus, um das zu beheben",
    }
    /// The same after `install --replace` was interrupted, or did not get
    /// through. `install` tries the new version once more and brings the one
    /// before back if that does not stay; the setup says so itself.
    ProcessorHalfReplaced { name: &'a str, setup: &'a str } => {
        en: "Replacing {name} did not finish, so others may hear you \
             unprocessed. The version before is kept: run {setup} install to \
             finish",
        de: "{name} wurde nicht fertig ersetzt; andere hören dich womöglich \
             unbearbeitet. Die vorige Version ist noch da: Führe {setup} \
             install aus",
    }
    /// Before the first installation every user of the machine can put
    /// something in that place.
    ProcessorForeign { name: &'a str, setup: &'a str } => {
        en: "The setup folder, or a file in it, is not from {name}'s setup, so \
             nothing in it is believed. Run {setup} uninstall: it says what is \
             in the way",
        de: "Der Setup-Ordner oder eine Datei darin stammt nicht vom Setup von \
             {name}, deshalb wird nichts davon geglaubt. Führe {setup} \
             uninstall aus: Es sagt, was im Weg ist",
    }
    ProcessorUnreadable { name: &'a str, setup: &'a str } => {
        en: "{name} cannot read how this microphone was set up. Run {setup} \
             uninstall: it takes everything back or says what is in the way",
        de: "{name} kann nicht lesen, wie dieses Mikrofon eingerichtet wurde. \
             Führe {setup} uninstall aus: Das nimmt alles zurück oder nennt das \
             Hindernis",
    }
    /// The setup cannot do anything about these two either.
    ProcessorUnreadableInUse => {
        en: "Another program keeps the record of this microphone's setup \
             open. Close that program, or restart the computer",
        de: "Ein anderes Programm hält die Aufzeichnung zur Einrichtung \
             dieses Mikrofons offen. Schließ es, oder starte den Computer \
             neu",
    }
    ProcessorUnreadableNewer { name: &'a str } => {
        en: "A newer {name} has set up this microphone. Use that one to \
             change or remove it",
        de: "Ein neueres {name} hat dieses Mikrofon eingerichtet. Ändern und \
             entfernen kannst du es nur damit",
    }
    /// Not only for this microphone: no program has any sound.
    ProcessorSoundOff { setup: &'a str } => {
        en: "Windows' sound is not running. Run {setup} start-audio, or \
             restart the computer",
        de: "Der Ton von Windows läuft nicht. Führe {setup} start-audio aus, \
             oder starte den Computer neu",
    }
    /// By hand first: that leaves the sound running. But Windows also switches
    /// them off itself, if the effect keeps failing, and then does so again at
    /// once.
    ProcessorSwitchedOff { setup: &'a str } => {
        en: "The audio enhancements of this microphone are off, so others \
             hear you unprocessed. Switch them on in Windows' sound settings \
             (in a list: the device's default effects). If they go off again, \
             run {setup} install",
        de: "Die Audioverbesserungen dieses Mikrofons sind aus; andere hören \
             dich unbearbeitet. Schalte sie in den Soundeinstellungen von \
             Windows ein (in einer Liste: die Standardeffekte des Geräts). \
             Gehen sie wieder aus, führe {setup} install aus",
    }
    ProcessorNotRunning { name: &'a str, setup: &'a str } => {
        en: "Windows does not run {name} on this microphone, so others hear \
             you unprocessed. Run {setup} install: it tests and repairs \
             that",
        de: "Windows führt {name} an diesem Mikrofon nicht aus; andere hören \
             dich unbearbeitet. Führe {setup} install aus: Das prüft und \
             repariert es",
    }
    /// `rate` is what the microphone is set to.
    ProcessorWrongRate { name: &'a str, rate: Amount } => {
        en: "The microphone runs at {rate}, which {name} cannot process; \
             choose 48\u{a0}kHz in Windows' sound settings",
        de: "Das Mikrofon läuft mit {rate}, damit kann {name} nicht \
             arbeiten; stell in den Soundeinstellungen von Windows \
             48\u{a0}kHz ein",
    }
    ProcessorFaulted => {
        en: "The processing has failed for one of your programs; it sends \
             your voice unprocessed until you restart it",
        de: "Die Bearbeitung ist bei einem deiner Programme ausgefallen; es \
             überträgt dich unbearbeitet, bis du es neu startest",
    }
    ProcessorAccessDenied => {
        en: "Windows does not let desktop apps use the microphone; you can \
             allow it in Windows' privacy settings",
        de: "Windows erlaubt Desktop-Apps keinen Zugriff auf das Mikrofon; \
             zulassen kannst du ihn in den Datenschutzeinstellungen",
    }
    ProcessorExclusiveUse { name: &'a str } => {
        en: "Another program uses the microphone exclusively, which bypasses \
             {name}. Switch off exclusive mode in that program",
        de: "Ein anderes Programm nutzt das Mikrofon exklusiv und umgeht so \
             {name}. Schalte den exklusiven Modus in diesem Programm aus",
    }
    ProcessorMicrophoneGone { microphone: &'a str } => {
        en: "Not connected or switched off: {microphone}",
        de: "Nicht angeschlossen oder ausgeschaltet: {microphone}",
    }
    ProcessorOtherUser => {
        en: "Another user of this computer is active; their settings apply \
             to the microphone",
        de: "Ein anderer Benutzer dieses Computers ist aktiv; für das \
             Mikrofon gelten dessen Einstellungen",
    }
    /// `detail` is what the system said, mostly that another program has the
    /// file open. That is over in seconds, or the program has to be closed.
    ProcessorOutOfReach { detail: &'a str } => {
        en: "Your settings do not reach the effect: {detail}",
        de: "Einstellungen erreichen den Effekt nicht: {detail}",
    }
    /// `detail` is what the system said.
    ProcessorProblem { detail: &'a str } => {
        en: "There is a problem with the microphone: {detail}",
        de: "Es gibt ein Problem mit dem Mikrofon: {detail}",
    }
    /// The same where nothing more is known.
    ProcessorUnknownProblem { setup: &'a str } => {
        en: "There is a problem with the microphone. {setup} status may say \
             more",
        de: "Es gibt ein Problem mit dem Mikrofon. Mehr sagt vielleicht \
             {setup} status",
    }
    /// "May": one of another build takes all settings as long as it reads the
    /// same shared block.
    ProcessorOutdatedHere { name: &'a str } => {
        en: "Another version of {name} is on this microphone, so some of what \
             you set may not work",
        de: "An diesem Mikrofon ist eine andere Version von {name}; womöglich \
             wirken nicht alle Einstellungen",
    }
    ProcessorIncompleteHere { name: &'a str } => {
        en: "{name} is only partly set up on this microphone, so others may \
             hear you unprocessed",
        de: "{name} ist an diesem Mikrofon nur teilweise eingerichtet; \
             andere hören dich womöglich unbearbeitet",
    }
    ProcessorHalfReplacedHere { name: &'a str } => {
        en: "Replacing {name} did not finish, so others may hear you \
             unprocessed. The version before is kept",
        de: "{name} wurde nicht fertig ersetzt; andere hören dich womöglich \
             unbearbeitet. Die vorige Version ist noch da",
    }
    ProcessorNewerHere { name: &'a str } => {
        en: "A newer {name} is on this microphone. Use that one, or remove it \
             in the settings menu",
        de: "Auf diesem Mikrofon ist ein neueres {name}. Nimm dieses, oder \
             entferne es im Einstellungsmenü",
    }
    ProcessorSoundOffHere => {
        en: "Windows' sound is not running",
        de: "Der Ton von Windows läuft nicht",
    }
    /// What can be done about it takes more than the banner has room for. It is
    /// on the page behind the button ([`Self::AskSwitchedOff`]).
    ProcessorSwitchedOffHere => {
        en: "The audio enhancements of this microphone are off, so others hear \
             you unprocessed",
        de: "Die Audioverbesserungen dieses Mikrofons sind aus; andere hören \
             dich unbearbeitet",
    }
    ProcessorNotRunningHere { name: &'a str } => {
        en: "Windows does not run {name} on this microphone, so others hear \
             you unprocessed",
        de: "Windows führt {name} an diesem Mikrofon nicht aus; andere hören \
             dich unbearbeitet",
    }
    ProcessorUnknownProblemHere => {
        en: "There is a problem with the microphone. If it does not go away, \
             restart the computer",
        de: "Es gibt ein Problem mit dem Mikrofon. Wenn es nicht weggeht, \
             starte den Computer neu",
    }
    /// `sheet` is a file of the package, which lies next to the program.
    ProcessorUnreadableHere { sheet: &'a str } => {
        en: "The record of this microphone is damaged. {sheet}, next to this \
             program, says what helps",
        de: "Die Aufzeichnung zu diesem Mikrofon ist beschädigt. Hilfe \
             (englisch): {sheet} neben diesem Programm",
    }
    ProcessorForeignHere { name: &'a str, sheet: &'a str } => {
        en: "The setup folder, or a file in it, is not from {name}'s setup. \
             {sheet}, next to this program, says what helps",
        de: "Im Setup-Ordner liegt Fremdes, oder er stammt nicht von {name}. \
             Hilfe (englisch): {sheet} neben diesem Programm",
    }
    /// In place of what is wrong after a repair that has changed nothing.
    ProcessorRepairInVain => {
        en: "Repairing did not help. Restart the computer; the setup's folder \
             has the log for a report",
        de: "Reparieren hat nicht geholfen. Starte den Computer neu; im \
             Setup-Ordner liegt das Protokoll",
    }
    /// The same after an update. It names the next try, since a window that is
    /// started anew offers it.
    ProcessorUpdateInVain => {
        en: "Updating did not work. Restart the computer and try again; the \
             setup's folder has the log",
        de: "Aktualisieren hat nicht geklappt. Starte den Computer neu und \
             versuch es noch einmal; im Setup-Ordner liegt das Protokoll",
    }
    /// The configuration could not be written. `reason` is one of the two
    /// below.
    NotSaved { reason: &'a str } => {
        en: "Could not save the settings: {reason}",
        de: "Einstellungen konnten nicht gespeichert werden: {reason}",
    }
    /// The system did not show the folder with the logs when it was asked
    /// to ([`Self::OpenLogFolder`]). It names the folder, so that the user
    /// can go there without that. A click puts it away.
    LogFolderNotShown { folder: &'a str } => {
        en: "The log folder could not be opened: {folder}",
        de: "Der Protokollordner ließ sich nicht öffnen: {folder}",
    }
    /// The same for the folder of the setup, and for two pages of Windows'
    /// settings.
    SetupFolderNotShown { folder: &'a str } => {
        en: "The setup folder could not be opened: {folder}",
        de: "Der Setup-Ordner ließ sich nicht öffnen: {folder}",
    }
    SoundSettingsNotShown => {
        en: "Windows' settings could not be opened. Look there under System > \
             Sound",
        de: "Die Einstellungen von Windows ließen sich nicht öffnen. Sieh dort \
             unter System > Sound nach",
    }
    PrivacySettingsNotShown => {
        en: "Windows' settings could not be opened. Look there under Privacy \
             & security > Microphone",
        de: "Die Einstellungen von Windows ließen sich nicht öffnen. Sieh dort \
             unter Datenschutz und Sicherheit > Mikrofon nach",
    }
    /// Something went wrong with a file; `detail` is what the operating
    /// system or the library that reads the file said.
    FileProblem { file: &'a str, detail: &'a str } => {
        en: "{file}: {detail}",
        de: "{file}: {detail}",
    }
    /// A configuration file holds a number that is infinite or no number
    /// at all; `key` is where.
    UnusableNumber { file: &'a str, key: &'a str } => {
        en: "{file}: {key} is not a number that can be used",
        de: "{file}: {key} ist keine Zahl, mit der sich arbeiten lässt",
    }
    /// A text of the configuration is longer than anything it could
    /// name; `key` is where.
    TextTooLong { file: &'a str, key: &'a str } => {
        en: "{file}: {key} is too long",
        de: "{file}: {key} ist zu lang",
    }
    /// A text of the configuration holds a character that no name has.
    ControlCharacter { file: &'a str, key: &'a str } => {
        en: "{file}: {key} contains a control character",
        de: "{file}: {key} enthält ein Steuerzeichen",
    }

    // --- The service -----------------------------------------------------
    //
    // The reasons are said in the window and on the command line alike, so
    // they keep to ASCII in English, like everything there.

    /// The window has no line to the service that does the processing.
    /// `reason` is one of the reasons below.
    NoConnection { reason: &'a str } => {
        en: "No connection to the background service: {reason}",
        de: "Keine Verbindung zum Hintergrunddienst: {reason}",
    }
    /// The button next to [`Self::NoConnection`] when the service that is
    /// running is of an older version: it ends that one and starts its own.
    RestartService => {
        en: "Restart it",
        de: "Neu starten",
    }
    ServiceEnded => {
        en: "the service was ended",
        de: "der Dienst wurde beendet",
    }
    ServiceLost => {
        en: "the service ended unexpectedly",
        de: "der Dienst hat sich unerwartet beendet",
    }
    ServiceNotStarted => {
        en: "the service could not be started",
        de: "der Dienst ließ sich nicht starten",
    }
    /// `detail` is what the operating system said.
    ServiceNotStartedBecause { detail: &'a str } => {
        en: "the service could not be started: {detail}",
        de: "der Dienst ließ sich nicht starten: {detail}",
    }
    /// `program` is the version of the service that is running.
    OlderService { program: &'a str, process: u32 } => {
        en: "a service of an older version is running (version {program}, \
             process {process})",
        de: "es läuft ein Dienst einer älteren Version (Version {program}, \
             Prozess {process})",
    }
    /// A newer service is left alone by an older window. What helps is
    /// said, because the button next to this only asks again; and said
    /// before the details, which are what a narrow window cuts off.
    NewerService { program: &'a str, process: u32 } => {
        en: "a service of a newer version is running; `deinklang quit` \
             ends it (version {program}, process {process})",
        de: "es läuft ein Dienst einer neueren Version; `deinklang quit` \
             beendet ihn (Version {program}, Prozess {process})",
    }
    /// The window was told which configuration file to use, and the
    /// service that is running keeps `file`. What helps comes before the
    /// name of the file, which can be long.
    OtherConfiguration { file: &'a str } => {
        en: "the service that is running keeps another configuration \
             file; `deinklang quit` ends it ({file})",
        de: "der laufende Dienst nutzt eine andere Konfigurationsdatei; \
             `deinklang quit` beendet ihn ({file})",
    }
    ServiceDropped => {
        en: "the service has closed the connection",
        de: "der Dienst hat die Verbindung geschlossen",
    }
    ServiceFull => {
        en: "the service takes no more connections",
        de: "der Dienst nimmt keine weitere Verbindung an",
    }
    /// Something listens where the service does, and it runs as another
    /// user.
    ServiceStranger => {
        en: "what listens in the place of the service is not yours",
        de: "an der Stelle des Dienstes lauscht etwas, das nicht dir gehört",
    }
    NoServiceRunning => {
        en: "no service is running",
        de: "es läuft kein Dienst",
    }
    ServiceSilent => {
        en: "the service does not answer",
        de: "der Dienst antwortet nicht",
    }
    ServiceNotEnded => {
        en: "the service did not end in time",
        de: "der Dienst hat sich nicht rechtzeitig beendet",
    }
    ServiceAlreadyRuns => {
        en: "the service is already running",
        de: "der Dienst läuft schon",
    }
    /// The service that is already running was started by a window.
    ServiceOfAWindowRuns => {
        en: "the service is already running; a window started it, and it \
             ends with its last window (`quit` ends it now)",
        de: "der Dienst läuft schon; ein Fenster hat ihn gestartet, und er \
             endet mit dem letzten Fenster (`quit` beendet ihn sofort)",
    }
    ServiceUnsupported => {
        en: "the service is not supported on this platform yet",
        de: "auf diesem System wird der Dienst noch nicht unterstützt",
    }
    /// `variable` is the variable of the environment that says where the
    /// files of a session are kept.
    NoPlaceForService { variable: &'a str } => {
        en: "{variable} is not set, so there is no place for the service",
        de: "{variable} ist nicht gesetzt, also gibt es keinen Ort für den \
             Dienst",
    }
    /// `directory` can be read or changed by other users.
    PlaceNotPrivate { directory: &'a str } => {
        en: "{directory} is not yours alone, so the service could not be \
             kept to yourself there",
        de: "{directory} gehört nicht dir allein, also ließe sich der \
             Dienst dort nicht vor anderen schützen",
    }
    /// `name` is the name of a pipe on Windows. Whoever comes first gets it,
    /// also another user.
    NameOfServiceTaken { name: &'a str } => {
        en: "another program holds the name {name}, which the service \
             needs, so the service cannot start",
        de: "ein anderes Programm hat den Namen {name} belegt, den der \
             Dienst braucht, also kann der Dienst nicht starten",
    }
    /// Said when a window is closed that could not tell the service what
    /// was set in it last, because the service was gone at that moment.
    NotHandedOver => {
        en: "what was set last in the window did not reach the service \
             and is not kept",
        de: "was zuletzt im Fenster eingestellt wurde, hat den Dienst \
             nicht erreicht und bleibt nicht erhalten",
    }
    /// Shown in a window that has come to a service on another
    /// configuration file than the one it was on, with something set in
    /// it that the service before was not told any more. A click puts it
    /// away.
    LeftBehind => {
        en: "What was set last in the window is not kept: the service \
             that is running now keeps another configuration file",
        de: "Was zuletzt im Fenster eingestellt wurde, bleibt nicht \
             erhalten: Der Dienst, der jetzt läuft, nutzt eine andere \
             Konfigurationsdatei",
    }
    /// Said when the window opens and cannot use a service. `reason` is
    /// one of the reasons above.
    WithoutService { reason: &'a str } => {
        en: "the window does the processing itself: {reason}",
        de: "das Fenster übernimmt die Bearbeitung selbst: {reason}",
    }

    // --- Levels ----------------------------------------------------------

    /// The card with the level meters, and the panel of the two gains.
    Levels => {
        en: "Levels",
        de: "Pegel",
    }
    /// Under the meter of the microphone signal.
    MeterIn => {
        en: "IN",
        de: "IN",
    }
    /// Under the meter of the processed signal.
    MeterOut => {
        en: "OUT",
        de: "OUT",
    }
    /// The button that switches to the unprocessed signal.
    HearOriginal => {
        en: "Hear original",
        de: "Original hören",
    }
    /// The same button while the unprocessed signal is passed on.
    OriginalOn => {
        en: "Original on",
        de: "Original aktiv",
    }
    OriginalHint => {
        en: "Switches to the unprocessed microphone signal, to compare.",
        de: "Schaltet zum Vergleich auf das unbearbeitete Mikrofonsignal um.",
    }

    // --- Tone ------------------------------------------------------------

    /// The card with the curve, the equaliser's stage and its panel.
    Tone => {
        en: "Tone",
        de: "Klang",
    }
    /// In the legend: the spectrum of what leaves the chain.
    LegendOutput => {
        en: "Output",
        de: "Ausgang",
    }
    /// In the legend: what low cut and equaliser do.
    LegendCurve => {
        en: "Tone curve",
        de: "Klangkurve",
    }
    /// The four bands of the equaliser, and the controls for three of them.
    Warmth => {
        en: "Warmth",
        de: "Wärme",
    }
    Mud => {
        en: "Mud",
        de: "Mulm",
    }
    Presence => {
        en: "Presence",
        de: "Präsenz",
    }
    Air => {
        en: "Air",
        de: "Luft",
    }

    // --- Signal path -----------------------------------------------------

    LowCut => {
        en: "Low cut",
        de: "Hochpass",
    }
    LowCutPurpose => {
        en: "Removes rumble and desk bumps below the voice.",
        de: "Entfernt Rumpeln und Trittschall unterhalb der Stimme.",
    }
    NoiseFilter => {
        en: "Noise filter",
        de: "Rauschfilter",
    }
    NoiseFilterPurpose => {
        en: "Removes fan, keyboard and room noise. \
             Works in blocks of 10\u{a0}ms to do so.",
        de: "Nimmt Lüfter, Tastatur und Raumrauschen heraus. \
             Arbeitet dafür in Blöcken von 10\u{a0}ms.",
    }
    /// The most the noise filter may take out: a limit, not a reading. It
    /// shares a narrow line with the stage's delay, so it has to be short:
    /// in the smallest window a word in front of the number ("up to", "bis")
    /// leaves no room between the two.
    UpTo { amount: Amount } => {
        en: "≤\u{a0}{amount}",
        de: "≤\u{a0}{amount}",
    }
    /// The stage that makes up for the distance to the microphone.
    Leveller => {
        en: "Leveller",
        de: "Leveller",
    }
    LevellerPurpose => {
        en: "Turns the voice up when the distance to the microphone is \
             greater than it was at calibration: slowly, and only while \
             somebody is speaking. Lets go at once when the voice comes \
             close again.",
        de: "Hebt die Stimme an, wenn der Abstand zum Mikrofon größer ist \
             als beim Einmessen: langsam und nur, solange gesprochen wird. \
             Lässt sofort nach, wenn die Stimme wieder nah ist.",
    }
    Gate => {
        en: "Gate",
        de: "Gate",
    }
    GatePurpose => {
        en: "Turns the microphone down while nobody is speaking.",
        de: "Dreht das Mikrofon leiser, solange niemand spricht.",
    }
    Compressor => {
        en: "Compressor",
        de: "Kompressor",
    }
    CompressorPurpose => {
        en: "Evens out loud and quiet passages.",
        de: "Gleicht laute und leise Stellen einander an.",
    }
    /// What the equaliser's stage shows where the others show a reading.
    Equaliser => {
        en: "EQ",
        de: "EQ",
    }
    EqualiserPurpose => {
        en: "Four bands for warmth, mud, presence and air.",
        de: "Vier Bänder für Wärme, Mulm, Präsenz und Luft.",
    }
    DeEsser => {
        en: "De-esser",
        de: "De-Esser",
    }
    DeEsserPurpose => {
        en: "Turns the treble down only during harsh S sounds.",
        de: "Senkt die Höhen nur während scharfer S-Laute ab.",
    }
    Limiter => {
        en: "Limiter",
        de: "Limiter",
    }
    LimiterPurpose => {
        en: "Catches peaks so that nothing clips. \
             Looks slightly ahead to do so.",
        de: "Fängt Spitzen ab, damit nichts übersteuert. \
             Schaut dafür ein Stück voraus.",
    }
    /// What a stage shows while it is switched off.
    Off => {
        en: "off",
        de: "aus",
    }
    /// A stage of the chain as a switch, for screen readers. `name` is the
    /// stage's name.
    StageSwitch { name: &'a str } => {
        en: "{name} stage",
        de: "Stufe {name}",
    }
    StageDelays { delay: Amount } => {
        en: "Delays the signal by {delay}.",
        de: "Verzögert das Signal um {delay}.",
    }
    StageDoesNotDelay => {
        en: "Does not delay the signal.",
        de: "Verzögert das Signal nicht.",
    }
    ClickSwitchesOff => {
        en: "Click to switch this stage off.",
        de: "Ein Klick schaltet die Stufe aus.",
    }
    ClickSwitchesOn => {
        en: "Click to switch this stage on.",
        de: "Ein Klick schaltet die Stufe ein.",
    }

    // --- Controls --------------------------------------------------------

    Controls => {
        en: "Controls",
        de: "Regler",
    }
    /// The view with seven controls.
    Simple => {
        en: "Simple",
        de: "Einfach",
    }
    /// The view with every parameter.
    Expert => {
        en: "Expert",
        de: "Experte",
    }
    /// The group of controls that tidy the signal up: what they take out
    /// of it, and how even it is.
    CleanUp => {
        en: "Clean up",
        de: "Aufräumen",
    }
    /// The group of controls that shape the tone.
    Colour => {
        en: "Colour",
        de: "Klangfarbe",
    }
    Noise => {
        en: "Noise",
        de: "Rauschen",
    }
    NoiseHint => {
        en: "quieter background",
        de: "Hintergrund leiser",
    }
    Sibilants => {
        en: "Sibilants",
        de: "Zischlaute",
    }
    SibilantsHint => {
        en: "tame harsh S sounds",
        de: "scharfe S-Laute zähmen",
    }
    Density => {
        en: "Density",
        de: "Dichte",
    }
    /// Brings loud and soft syllables closer together. (Not "level": the
    /// control next to it evens out the level over the distance.)
    DensityHint => {
        en: "even out syllables",
        de: "Silben angleichen",
    }
    /// The control that sets how much of a greater distance to the
    /// microphone is made up for. A soft hyphen marks where the name is
    /// broken: longer than its neighbours, it stands under its control in
    /// two lines.
    Levelling => {
        en: "Levelling",
        de: "Lautstärke\u{ad}ausgleich",
    }
    /// The same loudness whatever the distance to the microphone.
    LevellingHint => {
        en: "steady at any distance",
        de: "bei jedem Abstand",
    }
    WarmthHint => {
        en: "body in the lows",
        de: "Fülle in den Tiefen",
    }
    PresenceHint => {
        en: "clarity",
        de: "Verständlichkeit",
    }
    AirHint => {
        en: "openness in the highs",
        de: "Offenheit in den Höhen",
    }
    /// On a control whose stages are all switched off.
    ControlOff => {
        en: "Switched off. Click the stage in the chain above to switch it \
             back on.",
        de: "Ausgeschaltet. Ein Klick auf die Stufe in der Kette darüber \
             schaltet sie wieder ein.",
    }
    /// A parameter of the expert view for screen readers: the panel or
    /// band it belongs to, then its own name.
    ParameterOf { group: &'a str, name: &'a str } => {
        en: "{group} {name}",
        de: "{group} {name}",
    }
    InputGain => {
        en: "Input gain",
        de: "Vorverstärkung",
    }
    /// The gain at the end of the chain.
    Output => {
        en: "Output",
        de: "Ausgang",
    }
    Frequency => {
        en: "Frequency",
        de: "Frequenz",
    }
    /// How much the noise filter may take out.
    Reduction => {
        en: "Reduction",
        de: "Reduktion",
    }
    /// The most the leveller may turn the voice up.
    MaxGain => {
        en: "Max gain",
        de: "Grenze",
    }
    /// How much bass the leveller brings back along with its gain.
    Bass => {
        en: "Bass",
        de: "Tiefen",
    }
    Threshold => {
        en: "Threshold",
        de: "Schwelle",
    }
    /// How far a gate or the de-esser turns down at the most.
    Range => {
        en: "Range",
        de: "Absenkung",
    }
    Ratio => {
        en: "Ratio",
        de: "Verhältnis",
    }
    Attack => {
        en: "Attack",
        de: "Ansprechen",
    }
    Hold => {
        en: "Hold",
        de: "Halten",
    }
    Release => {
        en: "Release",
        de: "Abklingen",
    }
    Knee => {
        en: "Knee",
        de: "Knie",
    }
    /// The gain behind the compressor that makes up for what it took.
    MakeUp => {
        en: "Make-up",
        de: "Aufholen",
    }
    /// Where the de-esser splits the signal.
    SplitFrequency => {
        en: "Crossover",
        de: "Trennfrequenz",
    }
    /// From which share of treble on the de-esser takes a sound for an "s".
    Detection => {
        en: "Detection",
        de: "Erkennung",
    }
    /// The level the de-esser turns sibilants down to.
    TargetLevel => {
        en: "Target level",
        de: "Zielpegel",
    }
    /// The level the limiter lets nothing above.
    Ceiling => {
        en: "Ceiling",
        de: "Decke",
    }
    /// How far a band of the equaliser boosts or cuts.
    Gain => {
        en: "Gain",
        de: "Pegel",
    }
    /// How narrow a band of the equaliser is.
    Quality => {
        en: "Q",
        de: "Güte",
    }

    // --- Calibration -----------------------------------------------------

    CalibrationTitle => {
        en: "Calibration",
        de: "Einmessen",
    }
    /// `name` is the program's name; `silence` and `speech` are seconds.
    CalibrationIntro { name: &'a str, silence: u32, speech: u32 } => {
        en: "{name} first listens to the silent room for \
             {silence}\u{a0}seconds and then to your voice for \
             {speech}\u{a0}seconds. From the two it works out the input gain \
             and the gate threshold – the basis all the controls build on.",
        de: "{name} hört erst {silence}\u{a0}Sekunden in den stillen Raum \
             und danach {speech}\u{a0}Sekunden auf deine Stimme. Daraus \
             ergeben sich Vorverstärkung und Gate-Schwelle – die Grundlage, \
             auf der alle Regler arbeiten.",
    }
    CalibrationTip => {
        en: "Tip: Before you start, turn up the gain knob on your interface \
             until the input meter stays in the green while you speak.",
        de: "Tipp: Dreh vorher den Gain-Regler am Interface so weit auf, \
             dass die Eingangsanzeige beim Sprechen im grünen Bereich \
             bleibt.",
    }
    Cancel => {
        en: "Cancel",
        de: "Abbrechen",
    }
    StartMeasuring => {
        en: "Start measuring",
        de: "Messung starten",
    }
    SilenceTitle => {
        en: "Quiet for a moment, please …",
        de: "Bitte kurz still sein …",
    }
    SilenceBody => {
        en: "Measuring the noise of the room.",
        de: "Gemessen wird das Grundrauschen im Raum.",
    }
    /// The large countdown of the silent part, and below it what it runs down
    /// to.
    SecondsLeft { seconds: u32 } => {
        en: "{seconds}\u{a0}s",
        de: "{seconds}\u{a0}s",
    }
    UntilYourTurn => {
        en: "until it is your turn",
        de: "bis du dran bist",
    }
    SpeechTitle => {
        en: "Speak now",
        de: "Jetzt sprechen",
    }
    SpeechBody => {
        en: "Keep talking normally until the bar is full – as loud and as \
             close as you are in a voice chat.",
        de: "Sprich ganz normal weiter, bis der Balken voll ist – in der \
             Lautstärke und dem Abstand, die du auch im Voice-Chat hast.",
    }
    ResultTitle => {
        en: "Measurement complete",
        de: "Fertig gemessen",
    }
    /// The level of speech in the result.
    Voice => {
        en: "Voice",
        de: "Stimme",
    }
    /// The level of the silent room in the result.
    RoomNoise => {
        en: "Room noise",
        de: "Raumrauschen",
    }
    HintClipping => {
        en: "The signal is clipping. Turn the gain knob on your interface \
             down a little and measure again.",
        de: "Das Signal übersteuert. Dreh den Gain-Regler am Interface \
             etwas zurück und miss noch einmal.",
    }
    HintTooQuiet => {
        en: "Your voice is very quiet. Turn up the gain knob on your \
             interface or move closer to the microphone – that sounds \
             cleaner than boosting it in software.",
        de: "Die Stimme kommt sehr leise an. Dreh den Gain-Regler am \
             Interface weiter auf oder geh näher ans Mikrofon – das \
             klingt sauberer als Verstärkung in der Software.",
    }
    HintNoisy => {
        en: "Your voice is not much louder than the room noise. Moving \
             closer to the microphone helps more than any filter.",
        de: "Zwischen Stimme und Raumrauschen liegt wenig Abstand. Näher \
             ans Mikrofon zu gehen hilft mehr als jeder Filter.",
    }
    Discard => {
        en: "Discard",
        de: "Verwerfen",
    }
    Repeat => {
        en: "Repeat",
        de: "Wiederholen",
    }
    Apply => {
        en: "Apply",
        de: "Übernehmen",
    }
    FailedTitle => {
        en: "That did not work",
        de: "Das hat nicht geklappt",
    }
    NoSpeech => {
        en: "No voice was heard in the second part. Is the right microphone \
             selected at the top, and is the gain knob on your interface \
             turned up?",
        de: "Im zweiten Teil war keine Stimme zu erkennen. Ist oben das \
             richtige Mikrofon gewählt, und ist der Gain-Regler am \
             Interface aufgedreht?",
    }
    NoSignal => {
        en: "Nothing at all arrived from the microphone, not even silence. \
             Is it plugged in, and is the right one selected at the top?",
        de: "Vom Mikrofon kam überhaupt nichts an, nicht einmal Stille. Ist \
             es eingesteckt, und ist oben das richtige gewählt?",
    }
    /// The same two for a microphone that is processed in place, which is
    /// not chosen in the window. `microphone` is what the system calls it.
    NoSpeechInPlace { microphone: &'a str } => {
        en: "No voice was heard in the second part. Is “{microphone}” the \
             microphone you speak into, and is it turned up? On an audio \
             interface it has to be in input\u{a0}1.",
        de: "Im zweiten Teil war keine Stimme zu erkennen. Ist \
             „{microphone}“ das Mikrofon, in das du sprichst, und ist es \
             aufgedreht? An einem Audio-Interface gehört es in Eingang\u{a0}1.",
    }
    NoSignalInPlace { microphone: &'a str } => {
        en: "Nothing at all arrived from “{microphone}”, not even silence. \
             Is it plugged in, and does Windows let desktop apps use it? On \
             an audio interface it has to be in input\u{a0}1.",
        de: "Von „{microphone}“ kam überhaupt nichts an, nicht einmal \
             Stille. Ist es eingesteckt, und erlaubt Windows Desktop-Apps \
             den Zugriff darauf? An einem Audio-Interface gehört es in \
             Eingang\u{a0}1.",
    }
    TooShort => {
        en: "The recording was too short. Please try again.",
        de: "Die Aufnahme war zu kurz. Bitte noch einmal versuchen.",
    }
    Close => {
        en: "Close",
        de: "Schließen",
    }

    // --- Command line ----------------------------------------------------

    /// The help. `program` is the name of the command. The names of the
    /// commands and options are what is typed and stay as they are.
    /// `processing` is one of the two messages after this one, and `input` the
    /// third or, where the microphone is not chosen here, nothing.
    Usage { program: &'a str, processing: &'a str, input: &'a str } => {
        en: "\
Usage: {program} [COMMAND]

Without a command the window opens. {processing}

Commands:
  service                     Run the service until it is told to end, or, with
                              on_close = \"quit\", until its last window closes
  status                      Say whether the service is running, and how
  quit                        End the service
  devices                     List the microphones that can be used
  headless [--seconds N]      Run without a window and print the meters
  process IN.wav OUT.wav      Run a recording through the chain

Options:
{input}  --config FILE               Use this configuration file
  --for-window                With `service`: end with the last window
  -h, --help                  Show this help
",
        de: "\
Aufruf: {program} [BEFEHL]

Ohne Befehl öffnet sich das Fenster. {processing}

Befehle:
  service                     Den Dienst laufen lassen, bis er beendet wird;
                              mit on_close = \"quit\" bis zum letzten Fenster
  status                      Sagen, ob der Dienst läuft und wie
  quit                        Den Dienst beenden
  devices                     Die Mikrofone auflisten, die sich nutzen lassen
  headless [--seconds N]      Ohne Fenster laufen und die Pegel ausgeben
  process EIN.wav AUS.wav     Eine Aufnahme durch die Kette schicken

Optionen:
{input}  --config DATEI              Diese Konfigurationsdatei nutzen
  --for-window                Mit `service`: mit dem letzten Fenster enden
  -h, --help                  Diese Hilfe anzeigen
",
    }
    UsageByService => {
        en: "The processing is done by a service\n\
             in the background, which the window starts if none is running.",
        de: "Die Bearbeitung übernimmt ein Dienst\n\
             im Hintergrund, den das Fenster startet, wenn keiner läuft.",
    }
    UsageByEffect { setup: &'a str } => {
        en: "The processing is done by an effect\n\
             on the microphone, which \"{setup} install\" puts there.",
        de: "Die Bearbeitung übernimmt ein Effekt\n\
             am Mikrofon, den „{setup} install“ einrichtet.",
    }
    UsageInput => {
        en: "  --input ID                  Use this microphone (see `devices`)\n",
        de: "  --input ID                  Dieses Mikrofon nutzen (siehe `devices`)\n",
    }
    /// How the program reports a failure on the command line: who is
    /// speaking, then one of the messages here.
    Complaint { program: &'a str, problem: &'a str } => {
        en: "{program}: {problem}",
        de: "{program}: {problem}",
    }
    UnknownOption { option: &'a str } => {
        en: "unknown option {option}",
        de: "unbekannte Option {option}",
    }
    UnknownCommand { command: &'a str } => {
        en: "unknown command {command}",
        de: "unbekannter Befehl {command}",
    }
    /// `process` was given fewer or more than its two files.
    ProcessNeedsTwoFiles => {
        en: "process needs two files: IN.wav and OUT.wav",
        de: "process braucht zwei Dateien: EIN.wav und AUS.wav",
    }
    /// A command that takes nothing more was given something.
    UnexpectedArgument { argument: &'a str } => {
        en: "unexpected argument {argument}",
        de: "unerwartetes Argument {argument}",
    }
    NeedsValue { option: &'a str } => {
        en: "{option} needs a value",
        de: "{option} braucht einen Wert",
    }
    NeedsWholeNumber { option: &'a str } => {
        en: "{option} needs a whole number",
        de: "{option} braucht eine ganze Zahl",
    }
    /// `--input` was given on a system on which the setup chooses the
    /// microphone that is processed.
    InputBySetup { setup: &'a str } => {
        en: "--input has no effect on this system: \"{setup} install\" chooses \
             the microphone that is processed",
        de: "--input wirkt auf diesem System nicht: Welches Mikrofon \
             bearbeitet wird, legt „{setup} install“ fest",
    }
    /// `detail` is what the window system said.
    NoWindow { detail: &'a str } => {
        en: "could not open the window: {detail}",
        de: "das Fenster ließ sich nicht öffnen: {detail}",
    }
    /// Why the window could not be opened, on a computer without a graphics
    /// adapter it can be drawn with.
    NoGraphics => {
        en: "Windows offers no graphics adapter that can draw it. A current \
             driver for the graphics card may help.",
        de: "Windows bietet keinen Grafikadapter an, der es zeichnen kann. \
             Ein aktueller Treiber für die Grafikkarte hilft vielleicht.",
    }
    /// The window is gone, or stands still, because the program made a
    /// mistake. Said in a dialog where nobody reads the error output.
    Crashed => {
        en: "The window has crashed. The fault is in the program, not in \
             anything you did.",
        de: "Das Fenster ist abgestürzt. Der Fehler liegt im Programm und \
             nicht an dir.",
    }
    /// Where to read more about a failure: the name of the log.
    Details { log: &'a str } => {
        en: "Details: {log}",
        de: "Einzelheiten: {log}",
    }
    NoMicrophones => {
        en: "No microphones found.",
        de: "Keine Mikrofone gefunden.",
    }
    /// What `headless` prints first. `microphone` is the name under which
    /// other programs list the virtual microphone. The English wording
    /// keeps to plain quotation marks, as all English on the command line
    /// keeps to ASCII: it is what a terminal gets that says nothing about
    /// itself (`LANG=C`), and that need not know any other characters.
    Announcement { microphone: &'a str, delay: Column } => {
        en: "Running. Select \"{microphone}\" as the microphone in your voice \
             chat. Processing delay: {delay} ms. Press Ctrl+C to stop.",
        de: "Läuft. Wähle im Voice-Chat „{microphone}“ als Mikrofon. \
             Verzögerung durch die Bearbeitung: {delay} ms. Beenden mit \
             Strg+C.",
    }
    /// The same where the real microphone is processed in place.
    AnnouncementInPlace { delay: Column } => {
        en: "Running. The microphone itself is processed: keep it selected in \
             your voice chat. Processing delay: {delay} ms. Press Ctrl+C to \
             stop.",
        de: "Läuft. Bearbeitet wird das Mikrofon selbst: Lass es im \
             Voice-Chat ausgewählt. Verzögerung durch die Bearbeitung: \
             {delay} ms. Beenden mit Strg+C.",
    }
    WaitingForAudio => {
        en: "waiting for audio ...",
        de: "warte auf Ton ...",
    }
    /// One line of meters of `headless`: the two levels, how far the
    /// leveller turns up and each stage behind it turns down, and how sure
    /// the noise filter is to hear a voice. The levels are named as under
    /// the meters of the window; "Ein" and "Aus" would read as on and off.
    /// The leveller's column is the only one with a sign, because it is
    /// the only one that adds.
    Meters {
        input: Column,
        output: Column,
        leveller: Column,
        gate: Column,
        compressor: Column,
        deesser: Column,
        limiter: Column,
        voice: Column,
    } => {
        en: "in {input} dBFS | out {output} dBFS | level {leveller} | \
             gate {gate} | comp {compressor} | de-ess {deesser} | \
             limit {limiter} | voice {voice}%",
        de: "In {input} dBFS | Out {output} dBFS | Leveller {leveller} | \
             Gate {gate} | Komp. {compressor} | De-Esser {deesser} | \
             Limiter {limiter} | Stimme {voice} %",
    }
    /// What `service` says when it has started, on the error output like
    /// everything it says: nothing reads its output.
    ServiceStarted { process: u32 } => {
        en: "The service is running (process {process}).",
        de: "Der Dienst läuft (Prozess {process}).",
    }
    /// What `service` says when it ends, and why.
    ServiceEndsAsked => {
        en: "The service ends: it was asked to.",
        de: "Der Dienst endet: Er wurde darum gebeten.",
    }
    ServiceEndsSignal => {
        en: "The service ends: it received a signal.",
        de: "Der Dienst endet: Er hat ein Signal erhalten.",
    }
    ServiceEndsUnused => {
        en: "The service ends: its last window has gone.",
        de: "Der Dienst endet: Sein letztes Fenster ist zu.",
    }
    /// What `quit` says when the service has ended.
    ServiceHasEnded => {
        en: "The service has ended.",
        de: "Der Dienst ist beendet.",
    }
    /// What `status` and `quit` say when there is no service.
    NoService => {
        en: "No service is running.",
        de: "Es läuft kein Dienst.",
    }
    /// The lines of `status`: what is asked about, a colon, the answer.
    /// `program` is the version of the service.
    StatusService { process: u32, program: &'a str } => {
        en: "Service: running (process {process}, version {program})",
        de: "Dienst: läuft (Prozess {process}, Version {program})",
    }
    /// The service that is running does not speak with this program.
    StatusOtherVersion { process: u32, program: &'a str } => {
        en: "Service: running in another version (process {process}, \
             version {program})",
        de: "Dienst: läuft in einer anderen Version (Prozess {process}, \
             Version {program})",
    }
    /// How many windows are connected.
    StatusWindows { windows: u32 } => {
        en: "Windows: {windows}",
        de: "Fenster: {windows}",
    }
    /// `microphone` is the name under which other programs list the
    /// virtual microphone.
    StatusSoundRunning { microphone: &'a str } => {
        en: "Sound: running, as \"{microphone}\"",
        de: "Ton: läuft, als „{microphone}“",
    }
    /// The same two states of a microphone that is processed in place.
    StatusSoundInPlace { microphone: &'a str } => {
        en: "Sound: running, on \"{microphone}\"",
        de: "Ton: läuft, mit „{microphone}“",
    }
    StatusSoundReady { microphone: &'a str } => {
        en: "Sound: ready, on \"{microphone}\"; no other program is recording",
        de: "Ton: bereit, mit „{microphone}“; gerade nimmt kein anderes \
             Programm auf",
    }
    /// `problem` is one of the sentences about such a microphone.
    StatusSoundProblem { problem: &'a str } => {
        en: "Sound: {problem}",
        de: "Ton: {problem}",
    }
    StatusSoundConnecting => {
        en: "Sound: connecting to the audio system",
        de: "Ton: verbindet sich mit dem Audiosystem",
    }
    /// Also while the microphone gets its own sound back.
    StatusSoundSettingUp => {
        en: "Sound: a setup is at work on the microphone",
        de: "Ton: ein Setup arbeitet gerade am Mikrofon",
    }
    /// `reason` is why there is no audio.
    StatusSoundFailed { reason: &'a str } => {
        en: "Sound: none ({reason})",
        de: "Ton: keiner ({reason})",
    }
    StatusProcessingOn => {
        en: "Processing: on",
        de: "Bearbeitung: an",
    }
    StatusProcessingOff => {
        en: "Processing: off, the microphone is passed on as it is",
        de: "Bearbeitung: aus, das Mikrofon wird unverändert weitergegeben",
    }
    StatusEndsWithWindows => {
        en: "Ends: with its last window",
        de: "Endet: mit dem letzten Fenster",
    }
    StatusEndsWhenAsked => {
        en: "Ends: when it is told to (`quit`)",
        de: "Endet: wenn er beendet wird (`quit`)",
    }
    StatusConfiguration { file: &'a str } => {
        en: "Configuration: {file}",
        de: "Konfiguration: {file}",
    }
    StatusNoConfiguration => {
        en: "Configuration: kept in no file",
        de: "Konfiguration: in keiner Datei",
    }
    /// A recording has a sample rate the chain cannot run at.
    RateNotSupported { file: &'a str, rate: u32, rates: OrList<'a> } => {
        en: "{file}: the recording is at {rate} Hz, but the chain works at \
             {rates} Hz",
        de: "{file}: die Aufnahme hat {rate} Hz, die Kette arbeitet aber \
             mit {rates} Hz",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::numbers::Unit;

    /// Something to fill a message in with that is found again in it.
    pub(super) trait Sample {
        fn sample() -> Self;
    }

    impl Sample for &str {
        fn sample() -> Self {
            "<filled in>"
        }
    }

    impl Sample for u32 {
        fn sample() -> Self {
            7
        }
    }

    impl Sample for Amount {
        fn sample() -> Self {
            Amount::new(7.0, 0, Unit::None)
        }
    }

    impl Sample for Column {
        fn sample() -> Self {
            Column {
                value: 7.0,
                width: 1,
                decimals: 0,
                plus: false,
            }
        }
    }

    impl Sample for OrList<'_> {
        fn sample() -> Self {
            OrList(&[7])
        }
    }

    #[test]
    fn every_message_says_something_in_every_language() {
        let messages = one_of_each();
        assert!(messages.len() > 100);
        for message in &messages {
            for language in Language::ALL {
                let text = message.text(language, false);
                assert!(!text.trim().is_empty(), "{message:?} in {language:?}");
                // What it was filled in with is in it, in every language.
                let filled = format!("{message:?}").contains('{');
                let shows = text.contains("<filled in>") || text.contains('7');
                assert_eq!(filled, shows, "{message:?} in {language:?}: {text}");
            }
        }
    }

    #[test]
    fn the_help_lines_up_in_both_languages() {
        for language in Language::ALL {
            let help = Message::Usage {
                program: "x",
                processing: "x",
                input: &Message::UsageInput.text(language, false),
            };
            let help = help.text(language, false);
            let explained: Vec<&str> = help.lines().filter(|line| line.starts_with("  ")).collect();
            // Six commands, one of them in two lines, and four options.
            assert_eq!(explained.len(), 11);
            for line in explained {
                // What a line explains begins in the same column, and the
                // line fits a terminal.
                assert!(line.is_char_boundary(30), "{line}");
                assert_eq!(&line[28..30], "  ", "{line}");
                assert!(!line[30..].starts_with(' '), "{line}");
                assert!(line.chars().count() <= 80, "{line}");
            }
        }
    }
}
