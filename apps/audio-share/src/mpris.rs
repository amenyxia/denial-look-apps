//! MPRIS (org.mpris.MediaPlayer2) over the session bus.
//!
//! Denial's shell - the media card, quick settings tile, lock screen and media
//! keys - talks to media players through MPRIS, so this is what makes the app
//! show up as a real audio player instead of just a window that makes sound.
//!
//! The DBus side runs on its own thread. The UI sends state updates there, and
//! receives commands (play/pause/volume/quit) back through a channel.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, Value};

const PATH: &str = "/org/mpris/MediaPlayer2";
const NAME: &str = "org.mpris.MediaPlayer2.audio_share";
const TRACK: &str = "/io/github/mkckr0/audio_share/track";

/// Commands the shell asks us to perform.
#[derive(Clone, Debug)]
pub enum Command {
    Play,
    Pause,
    PlayPause,
    Stop,
    SetVolume(f64),
    Quit,
}

#[derive(Clone, Default)]
struct State {
    playback: String,
    title: String,
    artist: String,
    volume: f64,
}

/// The handle the UI keeps.
pub struct Mpris {
    updates: async_channel::Sender<Update>,
}

enum Update {
    Playback(String),
    Metadata { title: String, artist: String },
    Volume(f64),
}

impl Mpris {
    pub fn start(commands: mpsc::Sender<Command>) -> Option<Self> {
        let (sender, receiver) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("mpris".into())
            .spawn(move || {
                async_io::block_on(run(receiver, commands));
            })
            .ok()?;
        Some(Self { updates: sender })
    }

    pub fn set_playback(&self, status: &str) {
        let _ = self.updates.try_send(Update::Playback(status.to_owned()));
    }

    pub fn set_metadata(&self, title: &str, artist: &str) {
        let _ = self.updates.try_send(Update::Metadata {
            title: title.to_owned(),
            artist: artist.to_owned(),
        });
    }

    pub fn set_volume(&self, volume: f64) {
        let _ = self.updates.try_send(Update::Volume(volume));
    }
}

async fn run(updates: async_channel::Receiver<Update>, commands: mpsc::Sender<Command>) {
    let state = Arc::new(Mutex::new(State {
        playback: "Stopped".into(),
        title: "Audio Share".into(),
        volume: 1.0,
        ..State::default()
    }));

    let Ok(connection) = zbus::Connection::session().await else {
        return;
    };

    let player = Player {
        state: state.clone(),
        commands: commands.clone(),
    };
    let notifier = player.clone();

    let root = Root { commands };
    if connection.object_server().at(PATH, root).await.is_err() {
        return;
    }
    if connection.object_server().at(PATH, player).await.is_err() {
        return;
    }
    if connection.request_name(NAME).await.is_err() {
        return;
    }

    let Ok(emitter) = SignalEmitter::new(&connection, PATH) else {
        return;
    };

    while let Ok(update) = updates.recv().await {
        match update {
            Update::Playback(status) => {
                let changed = {
                    let mut state = state.lock().unwrap();
                    if state.playback == status {
                        false
                    } else {
                        state.playback = status;
                        true
                    }
                };
                if changed {
                    let _ = notifier.playback_status_changed(&emitter).await;
                }
            }
            Update::Metadata { title, artist } => {
                let changed = {
                    let mut state = state.lock().unwrap();
                    if state.title == title && state.artist == artist {
                        false
                    } else {
                        state.title = title;
                        state.artist = artist;
                        true
                    }
                };
                if changed {
                    let _ = notifier.metadata_changed(&emitter).await;
                }
            }
            Update::Volume(volume) => {
                let changed = {
                    let mut state = state.lock().unwrap();
                    if (state.volume - volume).abs() < f64::EPSILON {
                        false
                    } else {
                        state.volume = volume;
                        true
                    }
                };
                if changed {
                    let _ = notifier.volume_changed(&emitter).await;
                }
            }
        }
    }
}

#[derive(Clone)]
struct Root {
    commands: mpsc::Sender<Command>,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    fn raise(&self) {}

    fn quit(&self) {
        let _ = self.commands.send(Command::Quit);
    }

    #[zbus(property)]
    fn can_quit(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_raise(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn identity(&self) -> &str {
        "Audio Share"
    }

    #[zbus(property)]
    fn desktop_entry(&self) -> &str {
        "io.github.mkckr0.AudioShare"
    }

    #[zbus(property)]
    fn supported_uri_schemes(&self) -> Vec<&str> {
        Vec::new()
    }

    #[zbus(property)]
    fn supported_mime_types(&self) -> Vec<&str> {
        Vec::new()
    }
}

#[derive(Clone)]
struct Player {
    state: Arc<Mutex<State>>,
    commands: mpsc::Sender<Command>,
}

#[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::NotSupported("no next track".into()))
    }

    fn previous(&self) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::NotSupported("no previous track".into()))
    }

    fn pause(&self) {
        let _ = self.commands.send(Command::Pause);
    }

    fn play_pause(&self) {
        let _ = self.commands.send(Command::PlayPause);
    }

    fn stop(&self) {
        let _ = self.commands.send(Command::Stop);
    }

    fn play(&self) {
        let _ = self.commands.send(Command::Play);
    }

    fn seek(&self, _offset: i64) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::NotSupported("live stream".into()))
    }

    fn set_position(&self, _track_id: ObjectPath<'_>, _position: i64) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::NotSupported("live stream".into()))
    }

    fn open_uri(&self, _uri: &str) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::NotSupported("live stream".into()))
    }

    #[zbus(property)]
    fn playback_status(&self) -> String {
        self.state.lock().unwrap().playback.clone()
    }

    #[zbus(property)]
    fn loop_status(&self) -> &str {
        "None"
    }

    #[zbus(property)]
    fn rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn shuffle(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<String, Value<'static>> {
        let state = self.state.lock().unwrap();
        let mut metadata: HashMap<String, Value<'static>> = HashMap::new();
        metadata.insert(
            "mpris:trackid".into(),
            Value::from(ObjectPath::try_from(TRACK).unwrap()),
        );
        metadata.insert("xesam:title".into(), Value::from(state.title.clone()));
        if !state.artist.is_empty() {
            metadata.insert("xesam:artist".into(), Value::from(vec![state.artist.clone()]));
        }
        metadata
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.state.lock().unwrap().volume
    }

    #[zbus(property)]
    fn set_volume(&self, volume: f64) {
        let volume = volume.clamp(0.0, 2.0);
        self.state.lock().unwrap().volume = volume;
        let _ = self.commands.send(Command::SetVolume(volume));
    }

    #[zbus(property)]
    fn position(&self) -> i64 {
        0
    }

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        1.0
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }
}
