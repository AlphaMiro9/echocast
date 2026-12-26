//! Alle Texte der Oberfläche in fünf Sprachen. Eine neue Zeile ohne Übersetzung lässt sich nicht übersetzen, das prüft
//! schon der Compiler.

pub struct Texts {
    pub ready: &'static str,
    /// {} ist der Name dieses Geräts.
    pub choose: &'static str,
    pub connected: &'static str,
    pub loading: &'static str,
    pub retrying: &'static str,
    pub paused: &'static str,
    pub live: &'static str,
    pub play: &'static str,
    pub pause: &'static str,
    pub stop: &'static str,
    pub mute: &'static str,
    pub unmute: &'static str,
    pub volume: &'static str,
    pub position: &'static str,
    /// {} ist der Titel.
    pub failed: &'static str,
    pub no_network: &'static str,
    pub no_network_help: &'static str,
    pub no_avahi: &'static str,
    pub no_avahi_help: &'static str,
    pub port: &'static str,
    pub port_help: &'static str,
    pub no_sound: &'static str,
    pub no_sound_help: &'static str,
    pub firewall: &'static str,
    pub share: &'static str,
    pub share_failed: &'static str,
}

const DE: Texts = Texts {
    ready: "Bereit",
    choose: "Wähle in SwissEcho «{}» als Lautsprecher.",
    connected: "Handy verbunden",
    loading: "Lädt …",
    retrying: "Verbindung unterbrochen, neuer Versuch …",
    paused: "Pausiert",
    live: "Live",
    play: "Abspielen",
    pause: "Pause",
    stop: "Stopp",
    mute: "Stumm schalten",
    unmute: "Ton einschalten",
    volume: "Lautstärke",
    position: "Stelle in der Folge",
    failed: "«{}» lässt sich nicht abspielen.",
    no_network: "Kein Heimnetz",
    no_network_help: "Verbinde den Laptop mit dem WLAN, in dem auch dein Handy ist.",
    no_avahi: "Dein Handy sieht den Laptop nicht",
    no_avahi_help: "Der Dienst Avahi läuft nicht. Installiere «avahi-daemon» oder starte den Laptop neu.",
    port: "Schon besetzt",
    port_help: "Ein anderes Programm empfängt bereits vom Handy. Sobald du es beendest, macht EchoCast von selbst weiter.",
    no_sound: "Kein Ton möglich",
    no_sound_help: "Es fehlen Teile von GStreamer. Installiere «gstreamer1.0-plugins-good» und starte EchoCast neu.",
    firewall: "Die Firewall lässt dein Handy noch nicht zum Laptop durch.",
    share: "Im WLAN freigeben",
    share_failed: "Das hat nicht geklappt. Versuche es nochmals.",
};

const FR: Texts = Texts {
    ready: "Prêt",
    choose: "Dans SwissEcho, choisis «{}» comme haut-parleur.",
    connected: "Téléphone connecté",
    loading: "Chargement …",
    retrying: "Connexion interrompue, nouvel essai …",
    paused: "En pause",
    live: "En direct",
    play: "Lire",
    pause: "Pause",
    stop: "Arrêter",
    mute: "Couper le son",
    unmute: "Rétablir le son",
    volume: "Volume",
    position: "Position dans l’épisode",
    failed: "Impossible de lire «{}».",
    no_network: "Pas de réseau domestique",
    no_network_help: "Connecte l’ordinateur au même wifi que ton téléphone.",
    no_avahi: "Ton téléphone ne voit pas l’ordinateur",
    no_avahi_help: "Le service Avahi ne fonctionne pas. Installe «avahi-daemon» ou redémarre l’ordinateur.",
    port: "Déjà occupé",
    port_help: "Un autre programme reçoit déjà le son du téléphone. Dès que tu le fermes, EchoCast reprend tout seul.",
    no_sound: "Aucun son possible",
    no_sound_help: "Il manque des éléments de GStreamer. Installe «gstreamer1.0-plugins-good» et redémarre EchoCast.",
    firewall: "Le pare-feu ne laisse pas encore passer ton téléphone.",
    share: "Autoriser dans le wifi",
    share_failed: "Cela n’a pas fonctionné. Essaie encore une fois.",
};

const IT: Texts = Texts {
    ready: "Pronto",
    choose: "In SwissEcho scegli «{}» come altoparlante.",
    connected: "Telefono collegato",
    loading: "Caricamento …",
    retrying: "Connessione interrotta, nuovo tentativo …",
    paused: "In pausa",
    live: "In diretta",
    play: "Riproduci",
    pause: "Pausa",
    stop: "Ferma",
    mute: "Disattiva l’audio",
    unmute: "Attiva l’audio",
    volume: "Volume",
    position: "Posizione nell’episodio",
    failed: "Impossibile riprodurre «{}».",
    no_network: "Nessuna rete domestica",
    no_network_help: "Collega il portatile allo stesso WLAN del tuo telefono.",
    no_avahi: "Il telefono non vede il portatile",
    no_avahi_help: "Il servizio Avahi non è attivo. Installa «avahi-daemon» o riavvia il portatile.",
    port: "Già occupato",
    port_help: "Un altro programma riceve già dal telefono. Appena lo chiudi, EchoCast riprende da solo.",
    no_sound: "Nessun audio possibile",
    no_sound_help: "Mancano parti di GStreamer. Installa «gstreamer1.0-plugins-good» e riavvia EchoCast.",
    firewall: "Il firewall non lascia ancora passare il tuo telefono.",
    share: "Consenti nel WLAN",
    share_failed: "Non ha funzionato. Riprova.",
};

const RM: Texts = Texts {
    ready: "Pront",
    choose: "Tscherna en SwissEcho «{}» sco autpledader.",
    connected: "Telefonin collià",
    loading: "Chargia …",
    retrying: "Colliaziun interrutta, nova emprova …",
    paused: "En pausa",
    live: "Live",
    play: "Far ir",
    pause: "Pausa",
    stop: "Fermar",
    mute: "Metter sin mit",
    unmute: "Activar il tun",
    volume: "Volumen",
    position: "Posiziun en l’episoda",
    failed: "Betg pussaivel da far ir «{}».",
    no_network: "Nagina rait a chasa",
    no_network_help: "Collia il laptop cun il medem WLAN sco tes telefonin.",
    no_avahi: "Tes telefonin na vesa betg il laptop",
    no_avahi_help: "Il servetsch Avahi na funcziunescha betg. Installescha «avahi-daemon» u reavia il laptop.",
    port: "Gia occupà",
    port_help: "In auter program retschaiva gia dal telefonin. Uschespert che ti al terminas, cuntinuescha EchoCast da sasez.",
    no_sound: "Nagin tun pussaivel",
    no_sound_help: "I mancan parts da GStreamer. Installescha «gstreamer1.0-plugins-good» e reavia EchoCast.",
    firewall: "Il firewall na lascha anc betg passar tes telefonin.",
    share: "Permetter en il WLAN",
    share_failed: "Quai n’ha betg funcziunà. Emprova anc ina giada.",
};

const EN: Texts = Texts {
    ready: "Ready",
    choose: "In SwissEcho, choose “{}” as the speaker.",
    connected: "Phone connected",
    loading: "Loading …",
    retrying: "Connection lost, trying again …",
    paused: "Paused",
    live: "Live",
    play: "Play",
    pause: "Pause",
    stop: "Stop",
    mute: "Mute",
    unmute: "Unmute",
    volume: "Volume",
    position: "Position in the episode",
    failed: "“{}” can’t be played.",
    no_network: "No home network",
    no_network_help: "Connect the laptop to the same Wi-Fi as your phone.",
    no_avahi: "Your phone can’t see the laptop",
    no_avahi_help: "The Avahi service isn’t running. Install “avahi-daemon” or restart the laptop.",
    port: "Already in use",
    port_help: "Another program is already receiving from the phone. Once you quit it, EchoCast carries on by itself.",
    no_sound: "No sound possible",
    no_sound_help: "Parts of GStreamer are missing. Install “gstreamer1.0-plugins-good” and restart EchoCast.",
    firewall: "The firewall doesn’t let your phone reach the laptop yet.",
    share: "Allow on Wi-Fi",
    share_failed: "That didn’t work. Please try again.",
};

/// Die Sprache des Systems; Unbekanntes bekommt Englisch.
pub fn system() -> &'static Texts {
    let set = |key| std::env::var(key).ok().filter(|v| !v.is_empty());
    choose(&["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(set).unwrap_or_default())
}

fn choose(locale: &str) -> &'static Texts {
    match locale.get(..2) {
        Some("de") => &DE,
        Some("fr") => &FR,
        Some("it") => &IT,
        Some("rm") => &RM,
        _ => &EN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaks_the_language_of_the_system() {
        let ready = |locale| choose(locale).ready;
        assert_eq!(
            [ready("de_CH.UTF-8"), ready("fr_CH"), ready("it"), ready("rm_CH"), ready("C"), ready("")],
            ["Bereit", "Prêt", "Pronto", "Pront", "Ready", "Ready"]
        );
        for texts in [&DE, &FR, &IT, &RM, &EN] {
            assert!(texts.choose.contains("{}") && texts.failed.contains("{}"));
        }
    }
}
