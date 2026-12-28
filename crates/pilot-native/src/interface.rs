//! The interface's adapter, as the app implements it (ADR 0015): the core's `Interface`, in the app's own types. The app says what hardware
//! it has and drives it; the core defines the tools.

use std::sync::Arc;

use async_trait::async_trait;
use pilot::interface as core;

use crate::{CapabilityError, Changes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum EndpointKind {
    Camera,
    /// The whole screen: seen as it is, or shown on.
    Display,
    /// An app's window, seen.
    Window,
    Microphone,
    /// What an app plays.
    AppSound,
    /// What the whole device plays.
    SystemSound,
    Speaker,
}

/// One of a device's: its kind, its name among others of its kind (`front`, `back`), and what the agent must know of it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Endpoint {
    pub kind: EndpointKind,
    pub name: Option<String>,
    /// Usable only while Waypoint is open on the device's screen.
    pub only_while_open: bool,
}

/// An app the person lets the interface use: the device's id for it, and its name.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct InterfaceApp {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RecordingFormat {
    Wav,
    M4a,
}

/// What a device has: the facts, never their words.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Hardware {
    pub sees: Vec<Endpoint>,
    pub hears: Vec<Endpoint>,
    pub speaks: Vec<Endpoint>,
    pub shows: Vec<Endpoint>,
    pub speech_to_words: bool,
    pub words_to_speech: bool,
    /// The first is the one it makes unless asked.
    pub formats: Vec<RecordingFormat>,
    /// It can read, press and type in apps' controls.
    pub controls: bool,
    pub apps: Vec<InterfaceApp>,
}

/// What an app's window shows, as its controls, each with the id the device gave it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AppControls {
    pub app: String,
    pub window: Option<String>,
    pub menus: Vec<String>,
    pub controls: Vec<String>,
    pub more: bool,
}

/// A recording, its words, or both.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Heard {
    pub recording: Option<Vec<u8>>,
    pub words: Option<String>,
}

/// What to say: a recording to play, or words.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Saying {
    Recording { data: Vec<u8>, mime_type: String },
    Words { words: String },
}

/// What to show: an image, or words.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Showing {
    Image { data: Vec<u8>, mime_type: String },
    Words { words: String },
}

/// A device's hardware, driven by the app. Each says why it could not, in words for the agent.
#[uniffi::export(foreign)]
#[async_trait]
pub trait InterfaceAdapter: Send + Sync {
    fn hardware(&self) -> Hardware;
    async fn read(&self, app: InterfaceApp, menu: Option<String>, find: Option<String>) -> Result<AppControls, CapabilityError>;
    async fn press(&self, control: String) -> Result<AppControls, CapabilityError>;
    async fn type_into(&self, control: String, text: String, replace: bool, enter: bool) -> Result<AppControls, CapabilityError>;
    /// A control in words, for the log: `Send in Mail`. Never what it holds.
    fn control(&self, id: String) -> Option<String>;
    /// JPEG, its longest side at most `largest`.
    async fn see(&self, source: Endpoint, app: Option<InterfaceApp>, largest: u32) -> Result<Vec<u8>, CapabilityError>;
    async fn hear(
        &self,
        source: Endpoint,
        app: Option<InterfaceApp>,
        seconds: f64,
        recording: Option<RecordingFormat>,
        words: bool,
    ) -> Result<Heard, CapabilityError>;
    async fn speak(&self, sink: Endpoint, what: Saying) -> Result<(), CapabilityError>;
    async fn show(&self, sink: Endpoint, what: Showing) -> Result<(), CapabilityError>;
    /// Listens to `source` until `phrases` says nobody follows, saying the words of each phrase as it ends (ADR 0012 decision 6).
    fn listen(&self, source: Endpoint, app: Option<InterfaceApp>, phrases: Arc<Changes>) -> Result<(), CapabilityError>;
}

/// The app's adapter, as the core's interface.
pub struct Driven(pub Arc<dyn InterfaceAdapter>);

fn kind(kind: EndpointKind) -> core::Kind {
    match kind {
        EndpointKind::Camera => core::Kind::Camera,
        EndpointKind::Display => core::Kind::Display,
        EndpointKind::Window => core::Kind::Window,
        EndpointKind::Microphone => core::Kind::Microphone,
        EndpointKind::AppSound => core::Kind::AppSound,
        EndpointKind::SystemSound => core::Kind::SystemSound,
        EndpointKind::Speaker => core::Kind::Speaker,
    }
}

fn endpoint(e: &core::Endpoint) -> Endpoint {
    let kind = match e.kind {
        core::Kind::Camera => EndpointKind::Camera,
        core::Kind::Display => EndpointKind::Display,
        core::Kind::Window => EndpointKind::Window,
        core::Kind::Microphone => EndpointKind::Microphone,
        core::Kind::AppSound => EndpointKind::AppSound,
        core::Kind::SystemSound => EndpointKind::SystemSound,
        core::Kind::Speaker => EndpointKind::Speaker,
    };
    Endpoint { kind, name: e.name.clone(), only_while_open: e.only_while_open }
}

fn app(app: &core::App) -> InterfaceApp {
    InterfaceApp { id: app.id.clone(), name: app.name.clone() }
}

fn controls(ui: AppControls) -> core::Ui {
    core::Ui { app: ui.app, window: ui.window, menus: ui.menus, controls: ui.controls, more: ui.more }
}

#[async_trait]
impl core::Interface for Driven {
    fn hardware(&self) -> core::Hardware {
        let h = self.0.hardware();
        let endpoints = |of: Vec<Endpoint>| {
            of.into_iter().map(|e| core::Endpoint { kind: kind(e.kind), name: e.name, only_while_open: e.only_while_open }).collect()
        };
        core::Hardware {
            sees: endpoints(h.sees),
            hears: endpoints(h.hears),
            speaks: endpoints(h.speaks),
            shows: endpoints(h.shows),
            speech_to_words: h.speech_to_words,
            words_to_speech: h.words_to_speech,
            formats: h
                .formats
                .into_iter()
                .map(|f| match f {
                    RecordingFormat::Wav => core::AudioFormat::Wav,
                    RecordingFormat::M4a => core::AudioFormat::M4a,
                })
                .collect(),
            controls: h.controls,
            apps: h.apps.into_iter().map(|a| core::App { id: a.id, name: a.name }).collect(),
        }
    }

    async fn read(&self, on: &core::App, menu: Option<&str>, find: Option<&str>) -> Result<core::Ui, String> {
        let read = self.0.read(app(on), menu.map(str::to_owned), find.map(str::to_owned)).await;
        read.map(controls).map_err(|e| e.to_string())
    }

    async fn press(&self, control: &str) -> Result<core::Ui, String> {
        self.0.press(control.to_owned()).await.map(controls).map_err(|e| e.to_string())
    }

    async fn type_into(&self, control: &str, text: &str, replace: bool, enter: bool) -> Result<core::Ui, String> {
        let typed = self.0.type_into(control.to_owned(), text.to_owned(), replace, enter).await;
        typed.map(controls).map_err(|e| e.to_string())
    }

    fn control(&self, id: &str) -> Option<String> {
        self.0.control(id.to_owned())
    }

    async fn see(&self, source: &core::Endpoint, of: Option<&core::App>, largest: u32) -> Result<Vec<u8>, String> {
        self.0.see(endpoint(source), of.map(app), largest).await.map_err(|e| e.to_string())
    }

    async fn hear(
        &self,
        source: &core::Endpoint,
        of: Option<&core::App>,
        seconds: f64,
        recording: Option<core::AudioFormat>,
        words: bool,
    ) -> Result<core::Heard, String> {
        let format = recording.map(|f| match f {
            core::AudioFormat::Wav => RecordingFormat::Wav,
            core::AudioFormat::M4a => RecordingFormat::M4a,
        });
        let heard = self.0.hear(endpoint(source), of.map(app), seconds, format, words).await.map_err(|e| e.to_string())?;
        Ok(core::Heard { recording: heard.recording, words: heard.words })
    }

    async fn speak(&self, sink: &core::Endpoint, what: core::Speech) -> Result<(), String> {
        let what = match what {
            core::Speech::Recording { data, mime_type } => Saying::Recording { data, mime_type },
            core::Speech::Words(words) => Saying::Words { words },
        };
        self.0.speak(endpoint(sink), what).await.map_err(|e| e.to_string())
    }

    fn listen(&self, source: &core::Endpoint, of: Option<&core::App>, phrases: core::Phrases) -> Result<(), String> {
        self.0.listen(endpoint(source), of.map(app), Arc::new(Changes::to(phrases))).map_err(|e| e.to_string())
    }

    async fn show(&self, sink: &core::Endpoint, what: core::Shown) -> Result<(), String> {
        let what = match what {
            core::Shown::Image { data, mime_type } => Showing::Image { data, mime_type },
            core::Shown::Words(words) => Showing::Words { words },
        };
        self.0.show(endpoint(sink), what).await.map_err(|e| e.to_string())
    }
}
