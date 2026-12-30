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

    // What the window shows in place of its controls while no microphone has
    // been set up for being processed in place. That is how everybody starts,
    // and no fault. `name` is the program's name, and `setup` the program that
    // sets a microphone up.

    SetUpTitle => {
        en: "Set up your microphone",
        de: "Richte dein Mikrofon ein",
    }
    SetUpAbout { name: &'a str } => {
        en: "{name} is not on any microphone yet, so others hear you \
             unprocessed. The setup puts it on the one you choose. You go on \
             using that microphone as before; what records from it gets the \
             processed voice.",
        de: "{name} ist noch auf keinem Mikrofon; andere hören dich \
             unbearbeitet. Das Setup bringt es auf das Mikrofon, das du \
             auswählst. Du benutzt es dann weiter wie bisher; was davon \
             aufnimmt, bekommt die bearbeitete Stimme.",
    }
    /// The first of two steps. Its command stands below it.
    SetUpList { name: &'a str } => {
        en: "Open a terminal in the folder of {name} and have the microphones \
             numbered:",
        de: "Öffne ein Terminal im Ordner von {name} und lass die Mikrofone \
             nummerieren:",
    }
    SetUpInstall => {
        en: "Set one of them up by its number, here the first:",
        de: "Richte eines davon mit seiner Nummer ein, hier das erste:",
    }
    /// What the setup costs whoever has typed the second command. It is all
    /// that is read before.
    SetUpNote => {
        en: "Windows asks for administrator rights. The setup can take a \
             minute or two and stops all sound for a few seconds, sometimes \
             more than once: better not during a call. Programs with sound \
             may have to be started again. This window notices by itself \
             when it is done.",
        de: "Windows fragt nach Administratorrechten. Das Setup kann ein bis \
             zwei Minuten dauern und hält allen Ton für ein paar Sekunden an, \
             manchmal mehrmals: also besser nicht während eines Gesprächs. \
             Programme mit Ton musst du danach vielleicht neu starten. Dieses \
             Fenster merkt von selbst, wenn es so weit ist.",
    }
    /// What is typed at a prompt is the same in every language. The prompt of
    /// PowerShell only finds a program of the folder it is in like this.
    CommandList { setup: &'a str } => {
        en: ".\\{setup} list",
        de: ".\\{setup} list",
    }
    CommandInstall { setup: &'a str } => {
        en: ".\\{setup} install --endpoint 1",
        de: ".\\{setup} install --endpoint 1",
    }
    /// The button next to a command, and what it says once it has done it.
    Copy => {
        en: "Copy",
        de: "Kopieren",
    }
    Copied => {
        en: "Copied",
        de: "Kopiert",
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
    // program's name. `setup` is the program that sets the microphone up: until
    // the window can do that itself, what helps is said by its commands.

    /// If the one that is installed is newer, the setup says that it takes
    /// `--downgrade` as well.
    ProcessorOutdated { name: &'a str, setup: &'a str } => {
        en: "This microphone was set up with another version of {name}, which \
             your settings do not reach. Run {setup} install to replace it",
        de: "Das Mikrofon wurde mit einer anderen Version von {name} \
             eingerichtet; Einstellungen wirken nicht. Führe {setup} install \
             aus, um sie zu ersetzen",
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
    /// Undone by hand and not by the setup: that is one switch and leaves
    /// the sound running.
    ProcessorSwitchedOff => {
        en: "The audio enhancements of this microphone are off, so others \
             hear you unprocessed. Switch them on in Windows' sound settings",
        de: "Die Audioverbesserungen dieses Mikrofons sind aus; andere hören \
             dich unbearbeitet. Schalte sie in den Soundeinstellungen von \
             Windows ein",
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
             microphone you speak into, and is it turned up?",
        de: "Im zweiten Teil war keine Stimme zu erkennen. Ist \
             „{microphone}“ das Mikrofon, in das du sprichst, und ist es \
             aufgedreht?",
    }
    NoSignalInPlace { microphone: &'a str } => {
        en: "Nothing at all arrived from “{microphone}”, not even silence. \
             Is it plugged in, and does Windows let desktop apps use it?",
        de: "Von „{microphone}“ kam überhaupt nichts an, nicht einmal \
             Stille. Ist es eingesteckt, und erlaubt Windows Desktop-Apps \
             den Zugriff darauf?",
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
