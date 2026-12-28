//! The interface (ADR 0012, 0015): a device's own hardware, as tools. The core defines them, the same on every device: `screen`, `click` and
//! `type` for an app's controls, `see`, `hear`, `speak` and `show`. A device's adapter says what hardware it has ([`Hardware`]) and drives it
//! ([`Interface`]); the core offers only what is there, checks every argument, says each call in words and makes the answers.

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use rmcp::model::{CallToolResult, ContentBlock, JsonObject, Tool};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::adapter::{AdapterError, Session, Watch};

/// Where a device says each phrase it hears while `hear` is followed (ADR 0012 decision 6): its words, or why it cannot go on. Nobody
/// follows any more once it is closed: then stop listening.
pub type Phrases = tokio::sync::mpsc::UnboundedSender<Result<Vec<ContentBlock>, String>>;

/// The connection's name, the prefix of its tools.
pub const CONNECTION: &str = "interface";
/// What it is, for the Hub and the device's own list.
pub const TITLE: &str = "Interface";

/// What it does on `device`, in a sentence for the Hub.
pub fn description(device: &str) -> String {
    format!("What this device's own hardware lets agents see, hear, say and show, and the apps it lets them use. On {device}.")
}
/// The longest side of an image, in pixels: as large as the models that look at it make use of.
pub const LARGEST: u32 = 1568;
/// How often a followed `see` looks.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(2);
/// How far a view must change to be a new one: the mean difference of its thumbnail's grey levels, out of 255.
const CHANGED: f64 = 3.0;
/// The longest a recording may be, in seconds.
pub const LONGEST: f64 = 60.0;
/// The most words said or shown at once, in characters.
const MOST_WORDS: usize = 4000;
/// The largest image or recording an agent may send, in bytes.
const MOST_BYTES: usize = 10 * 1024 * 1024;

/// A piece of hardware, or a surface, a device can see from, hear from, speak to or show on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub kind: Kind,
    pub name: Option<String>,
    /// Usable only while Waypoint is open on the device's screen (an iPhone's camera).
    pub only_while_open: bool,
}

/// An app the person lets the interface use: the device's id for it, and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub id: String,
    pub name: String,
}

/// How a recording is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    Wav,
    M4a,
}

impl AudioFormat {
    fn word(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::M4a => "m4a",
        }
    }

    fn mime_type(self) -> &'static str {
        match self {
            Self::Wav => "audio/wav",
            Self::M4a => "audio/mp4",
        }
    }
}

/// What a device has, as its adapter says it: the facts, never their words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hardware {
    /// What it sees from: cameras, its display, windows.
    pub sees: Vec<Endpoint>,
    /// What it hears from: its microphone, an app's sound, the system's.
    pub hears: Vec<Endpoint>,
    /// What it speaks to.
    pub speaks: Vec<Endpoint>,
    /// What it shows on.
    pub shows: Vec<Endpoint>,
    /// It turns speech into words, and words into speech.
    pub speech_to_words: bool,
    pub words_to_speech: bool,
    /// The recording formats it makes; the first is the one it makes unless asked.
    pub formats: Vec<AudioFormat>,
    /// It can read, press and type in apps' controls.
    pub controls: bool,
    /// The apps the person lets it use: their controls, windows and sound.
    pub apps: Vec<App>,
}

/// What an app's window shows, as its controls.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ui {
    pub app: String,
    pub window: Option<String>,
    pub menus: Vec<String>,
    /// Each with the id the device gave it, to press or type into: `3.12 button Send`.
    pub controls: Vec<String>,
    /// There was more than fits.
    pub more: bool,
}

/// A recording, its words, or both.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Heard {
    pub recording: Option<Vec<u8>>,
    pub words: Option<String>,
}

/// What to say: a recording to play, or words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Speech {
    Recording { data: Vec<u8>, mime_type: String },
    Words(String),
}

/// What to show: an image, or words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    Image { data: Vec<u8>, mime_type: String },
    Words(String),
}

/// A device's hardware, driven. Each says why it could not, in words for the agent.
#[async_trait]
pub trait Interface: Send + Sync + 'static {
    /// What it has now.
    fn hardware(&self) -> Hardware;
    /// An app's controls, or those of one of its menus, or only those with `find` in them.
    async fn read(&self, app: &App, menu: Option<&str>, find: Option<&str>) -> Result<Ui, String>;
    /// Presses a control, by its id; then what the app shows.
    async fn press(&self, control: &str) -> Result<Ui, String>;
    /// Types into a field, by its id; then what the app shows.
    async fn type_into(&self, control: &str, text: &str, replace: bool, enter: bool) -> Result<Ui, String>;
    /// A control in words, for the log: `Send in Mail`. Never what it holds.
    fn control(&self, id: &str) -> Option<String>;
    /// An image of what `source` shows now, JPEG, its longest side at most `largest`.
    async fn see(&self, source: &Endpoint, app: Option<&App>, largest: u32) -> Result<Vec<u8>, String>;
    /// What `source` plays for `seconds`: a recording in `recording`'s format, its words, or both.
    async fn hear(
        &self,
        source: &Endpoint,
        app: Option<&App>,
        seconds: f64,
        recording: Option<AudioFormat>,
        words: bool,
    ) -> Result<Heard, String>;
    async fn speak(&self, sink: &Endpoint, what: Speech) -> Result<(), String>;
    async fn show(&self, sink: &Endpoint, what: Shown) -> Result<(), String>;
    /// Listens to `source` until nobody follows, saying the words of each phrase as it ends to `phrases`.
    fn listen(&self, source: &Endpoint, app: Option<&App>, phrases: Phrases) -> Result<(), String>;
}

impl Endpoint {
    /// How an agent names it: `camera.front`, `display`.
    fn id(&self) -> String {
        let kind = match self.kind {
            Kind::Camera => "camera",
            Kind::Display => "display",
            Kind::Window => "window",
            Kind::Microphone => "microphone",
            Kind::AppSound => "app",
            Kind::SystemSound => "system",
            Kind::Speaker => "speaker",
        };
        self.name.as_ref().map_or_else(|| kind.to_owned(), |name| format!("{kind}.{name}"))
    }

    /// It in words: "the front camera", "Notes's sound".
    fn words(&self, app: Option<&App>) -> String {
        let app = app.map_or("an app", |app| app.name.as_str());
        let named = |what: &str| self.name.as_ref().map_or_else(|| format!("the {what}"), |name| format!("the {name} {what}"));
        match self.kind {
            Kind::Camera => named("camera"),
            Kind::Display => named("display"),
            Kind::Window => format!("a window of {app}"),
            Kind::Microphone => named("microphone"),
            Kind::AppSound => format!("the sound of {app}"),
            Kind::SystemSound => "the system's sound".to_owned(),
            Kind::Speaker => named("speaker"),
        }
    }

    /// Whether `app` names which of its kind.
    fn takes_app(&self) -> bool {
        matches!(self.kind, Kind::Window | Kind::AppSound)
    }
}

/// The interface as a connection of the device: its tools, built from what the device has.
pub struct InterfaceSession(pub Arc<dyn Interface>);

#[async_trait]
impl Session for InterfaceSession {
    async fn tools(&self) -> Result<Vec<Tool>, AdapterError> {
        let tools = definitions(&self.0.hardware());
        Ok(tools.into_iter().map(|tool| serde_json::from_value(tool).expect("the interface's own definitions")).collect())
    }

    async fn call(
        &self,
        tool: &str,
        arguments: Option<JsonObject>,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<CallToolResult, AdapterError> {
        let arguments = Value::Object(arguments.unwrap_or_default());
        // Either way it was answered: what the device could not do is for the agent to read, not a broken connection.
        Ok(match self.run(tool, arguments).await {
            Ok(content) => CallToolResult::success(content),
            Err(why) => CallToolResult::error(vec![ContentBlock::text(why)]),
        })
    }

    /// Followed, `hear` says each phrase as it ends, in words, for as long as it is followed (ADR 0012 decision 6); the rest are read again
    /// and again, as any tool.
    fn watch(&self, tool: &str, arguments: Option<&JsonObject>) -> Option<Watch> {
        let (changes, watch) = tokio::sync::mpsc::unbounded_channel();
        let arguments = Value::Object(arguments.cloned().unwrap_or_default());
        let started = match tool {
            "hear" => self.listen(arguments, changes.clone()),
            // Followed, `see` gives an image each time the view changes as a person would see it.
            "see" => self.look(arguments, changes.clone()),
            _ => return None,
        };
        if let Err(why) = started {
            let _ = changes.send(Err(why));
        }
        Some(watch)
    }

    fn about(&self, tool: &str, arguments: Option<&JsonObject>) -> Option<String> {
        let arguments = Value::Object(arguments.cloned().unwrap_or_default());
        let hardware = self.0.hardware();
        match tool {
            "screen" => Some(
                arguments["app"]
                    .as_str()
                    .and_then(|named| app(&hardware, named).ok())
                    .map_or_else(|| "the apps it can use".to_owned(), |app| app.name),
            ),
            "click" | "type" => arguments["id"].as_str().and_then(|id| self.0.control(id)),
            "see" => {
                let asked: See = serde_json::from_value(arguments).ok()?;
                let (source, app) = source_of(&hardware.sees, &hardware, &asked.source, asked.app.as_deref()).ok()?;
                Some(source.words(app.as_ref()))
            }
            "hear" => {
                let asked: Hear = serde_json::from_value(arguments).ok()?;
                let (source, app) = source_of(&hardware.hears, &hardware, &asked.source, asked.app.as_deref()).ok()?;
                Some(format!("{} for {} s", source.words(app.as_ref()), asked.seconds))
            }
            // Never what is said or shown, which is the agent's to the person.
            "speak" => Some(if arguments["words"].is_string() { "words, said aloud" } else { "a recording, played" }.to_owned()),
            "show" => Some(if arguments["words"].is_string() { "words, on the screen" } else { "an image, on the screen" }.to_owned()),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    app: Option<String>,
    menu: Option<String>,
    find: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Click {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Type {
    id: String,
    text: String,
    #[serde(default)]
    replace: bool,
    #[serde(default)]
    enter: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct See {
    source: String,
    app: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hear {
    source: String,
    app: Option<String>,
    seconds: f64,
    #[serde(rename = "as")]
    kept: Option<String>,
    format: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Media {
    data: String,
    mime_type: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Say {
    words: Option<String>,
    recording: Option<Media>,
    to: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Show {
    words: Option<String>,
    image: Option<Media>,
    on: Option<String>,
}

impl InterfaceSession {
    /// A followed `see`: an image now, then one each time the view has changed, until nobody follows.
    fn look(&self, arguments: Value, changes: Phrases) -> Result<(), String> {
        let hardware = self.0.hardware();
        let asked: See = serde_json::from_value(arguments).map_err(|e| format!("see's arguments: {e}"))?;
        let (source, app) = source_of(&hardware.sees, &hardware, &asked.source, asked.app.as_deref())?;
        let interface = self.0.clone();
        tokio::spawn(async move {
            // The last view given, as a glance at it, or as its bytes when it cannot be glanced at.
            let mut last: Option<(Option<Vec<u8>>, Vec<u8>)> = None;
            while !changes.is_closed() {
                match interface.see(&source, app.as_ref(), LARGEST).await {
                    Ok(image) => {
                        let glance = thumbnail(&image);
                        let new = match (&last, &glance) {
                            (None, _) => true,
                            (Some((Some(was), _)), Some(now)) => differs(was, now),
                            (Some((_, bytes)), _) => *bytes != image,
                        };
                        if new {
                            let block = ContentBlock::image(base64::engine::general_purpose::STANDARD.encode(&image), "image/jpeg");
                            if changes.send(Ok(vec![block])).is_err() {
                                return;
                            }
                            last = Some((glance, image));
                        }
                    }
                    Err(why) => {
                        let _ = changes.send(Err(why));
                        return;
                    }
                }
                tokio::time::sleep(LOOK_EVERY).await;
            }
        });
        Ok(())
    }

    /// A followed `hear`: phrases, in words. `seconds` is each call's, and a follow has its own.
    fn listen(&self, arguments: Value, phrases: Phrases) -> Result<(), String> {
        let hardware = self.0.hardware();
        if hardware.hears.is_empty() {
            return Err(format!("{CONNECTION}__hear is not available"));
        }
        if !hardware.speech_to_words {
            return Err("followed, hear gives what is said in words, and this device does not turn speech into words".to_owned());
        }
        let source = arguments["source"].as_str().ok_or("hear's arguments: source is required")?;
        if !matches!(arguments["as"].as_str(), None | Some("words")) {
            return Err("followed, hear gives what is said in words, a phrase at a time: as words".to_owned());
        }
        let (source, app) = source_of(&hardware.hears, &hardware, source, arguments["app"].as_str())?;
        self.0.listen(&source, app.as_ref(), phrases)
    }

    async fn run(&self, tool: &str, arguments: Value) -> Result<Vec<ContentBlock>, String> {
        let hardware = self.0.hardware();
        let parse = |what: &str| format!("{tool}'s arguments: {what}");
        match tool {
            "screen" if hardware.controls => {
                let asked: Read = serde_json::from_value(arguments).map_err(|e| parse(&e.to_string()))?;
                let Some(named) = asked.app else {
                    let apps: Vec<&str> = hardware.apps.iter().map(|app| app.name.as_str()).collect();
                    return Ok(vec![ContentBlock::text(json!({ "apps": apps }).to_string())]);
                };
                let app = app(&hardware, &named)?;
                ui(self.0.read(&app, asked.menu.as_deref(), asked.find.as_deref()).await?)
            }
            "click" if hardware.controls => {
                let asked: Click = serde_json::from_value(arguments).map_err(|e| parse(&e.to_string()))?;
                ui(self.0.press(&asked.id).await?)
            }
            "type" if hardware.controls => {
                let asked: Type = serde_json::from_value(arguments).map_err(|e| parse(&e.to_string()))?;
                ui(self.0.type_into(&asked.id, &asked.text, asked.replace, asked.enter).await?)
            }
            "see" if !hardware.sees.is_empty() => {
                let asked: See = serde_json::from_value(arguments).map_err(|e| parse(&e.to_string()))?;
                let (source, app) = source_of(&hardware.sees, &hardware, &asked.source, asked.app.as_deref())?;
                let image = self.0.see(&source, app.as_ref(), LARGEST).await?;
                Ok(vec![ContentBlock::image(base64::engine::general_purpose::STANDARD.encode(image), "image/jpeg")])
            }
            "hear" if !hardware.hears.is_empty() => {
                let asked: Hear = serde_json::from_value(arguments).map_err(|e| parse(&e.to_string()))?;
                let (source, app) = source_of(&hardware.hears, &hardware, &asked.source, asked.app.as_deref())?;
                if !(asked.seconds > 0.0 && asked.seconds <= LONGEST) {
                    return Err(format!("seconds must be more than 0 and at most {LONGEST}"));
                }
                let (recording, words) = match asked.kept.as_deref().unwrap_or("recording") {
                    "recording" => (true, false),
                    "words" | "both" if !hardware.speech_to_words => return Err("this device does not turn speech into words".to_owned()),
                    "words" => (false, true),
                    "both" => (true, true),
                    other => return Err(format!("as is recording, words or both, not {other}")),
                };
                let format = match asked.format.as_deref() {
                    None => *hardware.formats.first().ok_or("this device makes no recordings")?,
                    Some(named) => {
                        *hardware.formats.iter().find(|f| f.word() == named).ok_or_else(|| format!("this device makes no {named}"))?
                    }
                };
                let heard = self.0.hear(&source, app.as_ref(), asked.seconds, recording.then_some(format), words).await?;
                let mut content = Vec::new();
                if let Some(data) = heard.recording.filter(|_| recording) {
                    content.push(ContentBlock::audio(base64::engine::general_purpose::STANDARD.encode(data), format.mime_type()));
                }
                if words {
                    content.push(ContentBlock::text(heard.words.unwrap_or_default()));
                }
                Ok(content)
            }
            "speak" if !hardware.speaks.is_empty() => {
                let asked: Say = serde_json::from_value(arguments).map_err(|e| parse(&e.to_string()))?;
                let sink = sink(&hardware.speaks, asked.to.as_deref())?;
                let what = match (asked.words, asked.recording) {
                    (Some(_), _) if !hardware.words_to_speech => return Err("this device does not say words; send a recording".to_owned()),
                    (Some(words), None) => Speech::Words(words_of(words)?),
                    (None, Some(media)) => {
                        let (data, mime_type) = media_of(media, "audio/")?;
                        Speech::Recording { data, mime_type }
                    }
                    _ => return Err("give words or a recording, one of them".to_owned()),
                };
                self.0.speak(&sink, what).await?;
                Ok(vec![ContentBlock::text("Said.")])
            }
            "show" if !hardware.shows.is_empty() => {
                let asked: Show = serde_json::from_value(arguments).map_err(|e| parse(&e.to_string()))?;
                let sink = sink(&hardware.shows, asked.on.as_deref())?;
                let what = match (asked.words, asked.image) {
                    (Some(words), None) => Shown::Words(words_of(words)?),
                    (None, Some(media)) => {
                        let (data, mime_type) = media_of(media, "image/")?;
                        Shown::Image { data, mime_type }
                    }
                    _ => return Err("give words or an image, one of them".to_owned()),
                };
                self.0.show(&sink, what).await?;
                Ok(vec![ContentBlock::text("Shown.")])
            }
            _ => Err(format!("{CONNECTION}__{tool} is not available")),
        }
    }
}

/// The app the person let it use, by its name or id.
fn app(hardware: &Hardware, named: &str) -> Result<App, String> {
    let named = named.trim();
    hardware
        .apps
        .iter()
        .find(|app| app.name.eq_ignore_ascii_case(named) || app.id.eq_ignore_ascii_case(named))
        .cloned()
        .ok_or_else(|| format!("{named} is not one of the apps this can use"))
}

/// The source asked for, and the app it is of.
fn source_of(of: &[Endpoint], hardware: &Hardware, id: &str, app_named: Option<&str>) -> Result<(Endpoint, Option<App>), String> {
    let source = of.iter().find(|one| one.id() == id).cloned().ok_or_else(|| format!("this device has no {id}"))?;
    let app = match (source.takes_app(), app_named) {
        (true, Some(named)) => Some(app(hardware, named)?),
        (true, None) => return Err(format!("{id} needs app: which one")),
        (false, Some(_)) => return Err(format!("{id} takes no app")),
        (false, None) => None,
    };
    Ok((source, app))
}

/// The sink asked for, or the only one.
fn sink(of: &[Endpoint], id: Option<&str>) -> Result<Endpoint, String> {
    match id {
        Some(id) => of.iter().find(|one| one.id() == id).cloned().ok_or_else(|| format!("this device has no {id}")),
        None => of.first().cloned().ok_or_else(|| "this device has none".to_owned()),
    }
}

fn words_of(words: String) -> Result<String, String> {
    match words.trim() {
        "" => Err("words must not be empty".to_owned()),
        _ if words.chars().count() > MOST_WORDS => Err(format!("at most {MOST_WORDS} characters at once")),
        _ => Ok(words),
    }
}

fn media_of(media: Media, kind: &str) -> Result<(Vec<u8>, String), String> {
    if !media.mime_type.starts_with(kind) {
        return Err(format!("{} is not {kind}*", media.mime_type));
    }
    let data = base64::engine::general_purpose::STANDARD.decode(media.data.trim()).map_err(|e| format!("data is not base64: {e}"))?;
    if data.len() > MOST_BYTES {
        return Err(format!("at most {} MB at once", MOST_BYTES / 1024 / 1024));
    }
    Ok((data, media.mime_type))
}

fn ui(ui: Ui) -> Result<Vec<ContentBlock>, String> {
    let mut answer = json!({ "app": ui.app, "window": ui.window, "menus": ui.menus, "controls": ui.controls });
    if ui.more {
        answer["more"] = json!(true);
    }
    Ok(vec![ContentBlock::text(answer.to_string())])
}

/// A JPEG as 16 by 16 grey levels: what a glance tells of it. None if it is no JPEG this can read.
fn thumbnail(jpeg: &[u8]) -> Option<Vec<u8>> {
    let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()?;
    Some(image.resize_exact(16, 16, image::imageops::FilterType::Triangle).to_luma8().into_raw())
}

/// Whether two thumbnails differ as a person would see it: not by noise, nor a pixel or two.
fn differs(a: &[u8], b: &[u8]) -> bool {
    let total: u64 = a.iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
    a.len() != b.len() || total as f64 / a.len().max(1) as f64 > CHANGED
}

/// The tools a device with `hardware` offers, as MCP defines them.
fn definitions(hardware: &Hardware) -> Vec<Value> {
    let ids = |of: &[Endpoint]| of.iter().map(Endpoint::id).collect::<Vec<_>>();
    // What the agent must know of some: when they work.
    let notes = |of: &[Endpoint]| {
        let open: Vec<String> = of.iter().filter(|one| one.only_while_open).map(Endpoint::id).collect();
        if open.is_empty() {
            String::new()
        } else {
            format!(" {} works only while Waypoint is open on the device's screen.", open.join(", "))
        }
    };
    let apps = "The app's name, for a window or an app's sound: one of those screen lists.";
    // What a device has, in words for a tool's description: "its cameras and an app's window".
    let what = |of: &[Endpoint]| {
        let mut said: Vec<String> = Vec::new();
        for one in of {
            let word = match one.kind {
                Kind::Camera if of.iter().filter(|o| o.kind == Kind::Camera).count() > 1 => "its cameras",
                Kind::Camera => "its camera",
                Kind::Display => "its display",
                Kind::Window => "an app's window",
                Kind::Microphone => "its microphone",
                Kind::AppSound => "an app's sound",
                Kind::SystemSound => "the system's sound",
                Kind::Speaker => "its speaker",
            };
            if !said.iter().any(|s| s == word) {
                said.push(word.to_owned());
            }
        }
        match said.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
            None => String::new(),
        }
    };
    let mut tools = Vec::new();
    if hardware.controls {
        tools.push(json!({
            "name": "screen", "title": "See an app",
            "description": "What an app's window shows, as a list of its texts, buttons and fields, each with an id to click or type into. Without app, the apps this can use. Use an app's own tools where it has them; this is for those that have none.",
            "inputSchema": { "type": "object", "properties": {
                "app": { "type": "string", "description": "The app's name. It is opened, behind the others, if it is closed." },
                "menu": { "type": "string", "description": "List what is in this menu of its menu bar instead." },
                "find": { "type": "string", "description": "Only what has this in it. For when there is more than fits." } } },
            "annotations": { "readOnlyHint": true, "openWorldHint": true }
        }));
        tools.push(json!({
            "name": "click", "title": "Press a control",
            "description": "Presses a button or link, chooses a menu's item, or selects a row, by its id. Refused if it has changed since it was listed. Gives what the app shows then.",
            "inputSchema": { "type": "object", "required": ["id"], "properties": { "id": { "type": "string", "description": "As listed: 3.12" } } },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": true }
        }));
        tools.push(json!({
            "name": "type", "title": "Type into a field",
            "description": "Adds text at the end of a field, or replaces what it holds. Password fields are refused. Gives what the app shows then.",
            "inputSchema": { "type": "object", "required": ["id", "text"], "properties": {
                "id": { "type": "string", "description": "As listed: 3.12" }, "text": { "type": "string" },
                "replace": { "type": "boolean", "description": "In place of what it holds." },
                "enter": { "type": "boolean", "description": "Press Return after, which sends or searches in many apps." } } },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": true }
        }));
    }
    if !hardware.sees.is_empty() {
        let mut properties = json!({ "source": { "type": "string", "enum": ids(&hardware.sees), "description": "What to look at." } });
        if hardware.sees.iter().any(Endpoint::takes_app) {
            properties["app"] = json!({ "type": "string", "description": apps });
        }
        tools.push(json!({
            "name": "see", "title": "Look",
            "description": format!("An image of what this device sees through {} now, JPEG. Followed, it gives a new image each time the view changes.{}",
                what(&hardware.sees), notes(&hardware.sees)),
            "inputSchema": { "type": "object", "required": ["source"], "properties": properties },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        }));
    }
    if !hardware.hears.is_empty() {
        let mut properties = json!({
            "source": { "type": "string", "enum": ids(&hardware.hears), "description": "What to listen to." },
            "seconds": { "type": "number", "exclusiveMinimum": 0, "maximum": LONGEST, "description": "How long to listen." } });
        if hardware.hears.iter().any(Endpoint::takes_app) {
            properties["app"] = json!({ "type": "string", "description": apps });
        }
        if hardware.speech_to_words {
            properties["as"] = json!({ "type": "string", "enum": ["recording", "words", "both"],
                "description": "A recording (the default), what was said in words, as this device makes them, or both." });
        }
        let formats: Vec<&str> = hardware.formats.iter().map(|f| f.word()).collect();
        if formats.len() > 1 {
            properties["format"] = json!({ "type": "string", "enum": formats, "description": format!("The recording's format; {} unless asked.", formats[0]) });
        }
        tools.push(json!({
            "name": "hear", "title": "Listen",
            "description": format!("Listens to {} on this device for a while, and gives a recording{}.{}{}", what(&hardware.hears),
                if hardware.speech_to_words { " or what was said in words" } else { "" },
                if hardware.speech_to_words { " Followed (as words), it gives each phrase in words as it is said, for as long as it is followed." } else { "" },
                notes(&hardware.hears)),
            "inputSchema": { "type": "object", "required": ["source", "seconds"], "properties": properties },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        }));
    }
    let media = |kind: &str| {
        json!({ "type": "object", "required": ["data", "mime_type"], "properties": {
        "data": { "type": "string", "description": "Base64." }, "mime_type": { "type": "string", "description": format!("{kind}/…") } } })
    };
    if !hardware.speaks.is_empty() {
        let mut properties = json!({ "recording": media("audio") });
        if hardware.words_to_speech {
            properties["words"] = json!({ "type": "string", "description": "Said aloud in the device's own voice." });
        }
        if hardware.speaks.len() > 1 {
            properties["to"] = json!({ "type": "string", "enum": ids(&hardware.speaks) });
        }
        tools.push(json!({
            "name": "speak", "title": "Speak",
            "description": format!("Plays a recording{} on this device's speaker, for whoever is near it.{}",
                if hardware.words_to_speech { ", or says words," } else { "" }, notes(&hardware.speaks)),
            "inputSchema": { "type": "object", "properties": properties },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true }
        }));
    }
    if !hardware.shows.is_empty() {
        let mut properties = json!({ "words": { "type": "string" }, "image": media("image") });
        if hardware.shows.len() > 1 {
            properties["on"] = json!({ "type": "string", "enum": ids(&hardware.shows) });
        }
        tools.push(json!({
            "name": "show", "title": "Show",
            "description": format!("Puts words or an image on this device's screen, for the person to see.{}", notes(&hardware.shows)),
            "inputSchema": { "type": "object", "properties": properties },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "openWorldHint": true }
        }));
    }
    tools
}

#[cfg(test)]
mod tests {
    use std::{sync::Mutex, time::Duration};

    use super::*;

    /// A device with what a test gives it, which says back what it was asked.
    #[derive(Default)]
    struct Fake {
        hardware: Hardware,
        asked: Mutex<Vec<String>>,
        /// What `see` gives, one after another, the last again and again.
        views: Mutex<Vec<Vec<u8>>>,
    }

    #[async_trait]
    impl Interface for Fake {
        fn hardware(&self) -> Hardware {
            self.hardware.clone()
        }
        async fn read(&self, app: &App, menu: Option<&str>, _: Option<&str>) -> Result<Ui, String> {
            self.asked.lock().unwrap().push(format!("read {} {menu:?}", app.id));
            Ok(Ui { app: app.name.clone(), controls: vec!["1.1 button Send".into()], ..Ui::default() })
        }
        async fn press(&self, control: &str) -> Result<Ui, String> {
            Err(format!("no control {control}; ask for the screen again"))
        }
        async fn type_into(&self, _: &str, _: &str, _: bool, _: bool) -> Result<Ui, String> {
            unreachable!()
        }
        fn control(&self, id: &str) -> Option<String> {
            Some(format!("{id} in Mail"))
        }
        async fn see(&self, source: &Endpoint, _: Option<&App>, largest: u32) -> Result<Vec<u8>, String> {
            let mut views = self.views.lock().unwrap();
            if views.is_empty() {
                self.asked.lock().unwrap().push(format!("see {} {largest}", source.id()));
                return Ok(vec![0xff, 0xd8, 0xff]);
            }
            Ok(if views.len() > 1 { views.remove(0) } else { views[0].clone() })
        }
        async fn hear(
            &self,
            source: &Endpoint,
            app: Option<&App>,
            seconds: f64,
            recording: Option<AudioFormat>,
            words: bool,
        ) -> Result<Heard, String> {
            self.asked.lock().unwrap().push(format!("hear {} {:?} {seconds} {recording:?} {words}", source.id(), app.map(|a| &a.id)));
            Ok(Heard { recording: recording.map(|_| b"RIFF".to_vec()), words: words.then(|| "hello".into()) })
        }
        async fn speak(&self, sink: &Endpoint, what: Speech) -> Result<(), String> {
            self.asked.lock().unwrap().push(format!("speak {} {what:?}", sink.id()));
            Ok(())
        }
        async fn show(&self, _: &Endpoint, what: Shown) -> Result<(), String> {
            self.asked.lock().unwrap().push(format!("show {what:?}"));
            Ok(())
        }
        fn listen(&self, source: &Endpoint, _: Option<&App>, phrases: Phrases) -> Result<(), String> {
            self.asked.lock().unwrap().push(format!("listen {}", source.id()));
            for said in ["hello", "how are you"] {
                phrases.send(Ok(vec![ContentBlock::text(said)])).unwrap();
            }
            Ok(())
        }
    }

    fn one(kind: Kind) -> Endpoint {
        Endpoint { kind, name: None, only_while_open: false }
    }

    fn mac() -> Hardware {
        Hardware {
            sees: vec![one(Kind::Camera), one(Kind::Display), one(Kind::Window)],
            hears: vec![one(Kind::Microphone), one(Kind::AppSound), one(Kind::SystemSound)],
            speaks: vec![one(Kind::Speaker)],
            shows: vec![one(Kind::Display)],
            speech_to_words: true,
            words_to_speech: true,
            formats: vec![AudioFormat::Wav, AudioFormat::M4a],
            controls: true,
            apps: vec![App { id: "com.apple.Notes".into(), name: "Notes".into() }],
        }
    }

    async fn names(session: &InterfaceSession) -> Vec<String> {
        session.tools().await.unwrap().into_iter().map(|t| t.name.to_string()).collect()
    }

    async fn call(session: &InterfaceSession, tool: &str, arguments: Value) -> CallToolResult {
        session.call(tool, arguments.as_object().cloned(), None, None).await.unwrap()
    }

    fn text(result: &CallToolResult) -> String {
        result.content.iter().filter_map(|c| c.as_text()).map(|t| t.text.clone()).collect()
    }

    #[tokio::test]
    async fn a_device_offers_only_what_it_has() {
        assert!(names(&InterfaceSession(Arc::new(Fake::default()))).await.is_empty(), "nothing: no interface");
        let pi = Fake {
            hardware: Hardware { speaks: vec![one(Kind::Speaker)], formats: vec![AudioFormat::Wav], ..Hardware::default() },
            ..Fake::default()
        };
        let pi = InterfaceSession(Arc::new(pi));
        assert_eq!(names(&pi).await, ["speak"], "a speaker only: speak");
        let speak = pi.tools().await.unwrap().remove(0);
        assert!(speak.input_schema.get("properties").unwrap().get("words").is_none(), "no voice of its own: recordings only");
        assert!(text(&call(&pi, "speak", json!({ "words": "hi" })).await).contains("does not say words"));
        assert!(text(&call(&pi, "see", json!({ "source": "camera" })).await).contains("not available"));

        let phone = Hardware {
            sees: vec![Endpoint { kind: Kind::Camera, name: Some("back".into()), only_while_open: true }],
            hears: vec![one(Kind::Microphone)],
            ..Hardware::default()
        };
        let phone = InterfaceSession(Arc::new(Fake { hardware: phone, ..Fake::default() }));
        assert_eq!(names(&phone).await, ["see", "hear"]);
        let see = phone.tools().await.unwrap().remove(0);
        let said = see.description.unwrap();
        assert!(said.contains("sees through its camera now") && said.contains("camera.back works only while Waypoint is open"), "{said}");
        assert_eq!(see.input_schema["properties"]["source"]["enum"], json!(["camera.back"]));
        assert!(see.input_schema["properties"].get("app").is_none(), "nothing of an app's to see");

        let mac = InterfaceSession(Arc::new(Fake { hardware: mac(), ..Fake::default() }));
        assert_eq!(names(&mac).await, ["screen", "click", "type", "see", "hear", "speak", "show"]);
    }

    #[tokio::test]
    async fn the_core_checks_every_argument_and_makes_the_answer() {
        let fake = Arc::new(Fake { hardware: mac(), ..Fake::default() });
        let mac = InterfaceSession(fake.clone());

        let image = call(&mac, "see", json!({ "source": "camera" })).await;
        assert_eq!(serde_json::to_value(&image.content).unwrap(), json!([{ "type": "image", "data": "/9j/", "mimeType": "image/jpeg" }]));
        assert!(text(&call(&mac, "see", json!({ "source": "window" })).await).contains("needs app"));
        assert!(text(&call(&mac, "see", json!({ "source": "window", "app": "Passwords" })).await).contains("not one of the apps"));
        assert!(text(&call(&mac, "see", json!({ "source": "camera.front" })).await).contains("has no camera.front"));

        let heard = call(&mac, "hear", json!({ "source": "app", "app": "notes", "seconds": 5, "as": "both", "format": "m4a" })).await;
        assert_eq!(
            serde_json::to_value(&heard.content).unwrap(),
            json!([{ "type": "audio", "data": "UklGRg==", "mimeType": "audio/mp4" }, { "type": "text", "text": "hello" }])
        );
        assert!(text(&call(&mac, "hear", json!({ "source": "microphone", "seconds": 600 })).await).contains("at most 60"));

        assert_eq!(text(&call(&mac, "speak", json!({ "words": "Dinner is ready" })).await), "Said.");
        assert!(
            text(&call(&mac, "speak", json!({ "recording": { "data": "!!", "mime_type": "audio/wav" } })).await).contains("not base64")
        );
        assert!(
            text(&call(&mac, "show", json!({ "image": { "data": "AAAA", "mime_type": "audio/wav" } })).await).contains("is not image/")
        );
        assert!(text(&call(&mac, "show", json!({})).await).contains("one of them"));

        let screen = text(&call(&mac, "screen", json!({ "app": "Notes" })).await);
        assert!(screen.contains("1.1 button Send"), "{screen}");
        assert_eq!(text(&call(&mac, "screen", json!({})).await), r#"{"apps":["Notes"]}"#);
        assert!(call(&mac, "click", json!({ "id": "9.9" })).await.is_error == Some(true));

        assert_eq!(
            *fake.asked.lock().unwrap(),
            [
                "see camera 1568",
                "hear app Some(\"com.apple.Notes\") 5 Some(M4a) true",
                "speak speaker Words(\"Dinner is ready\")",
                "read com.apple.Notes None"
            ],
            "only what passed the checks reached the device"
        );
    }

    #[tokio::test]
    async fn followed_hear_says_each_phrase_in_words() {
        let fake = Arc::new(Fake { hardware: mac(), ..Fake::default() });
        let session = InterfaceSession(fake.clone());
        let watch = |arguments: Value| session.watch("hear", arguments.as_object());
        let mut phrases = watch(json!({ "source": "microphone", "as": "words" })).expect("hear is watched");
        assert_eq!(
            (phrases.recv().await, phrases.recv().await),
            (Some(Ok(vec![ContentBlock::text("hello")])), Some(Ok(vec![ContentBlock::text("how are you")])))
        );
        let mut refused = watch(json!({ "source": "microphone", "as": "recording" })).unwrap();
        assert!(refused.recv().await.unwrap().unwrap_err().contains("as words"));
        let mut missing = watch(json!({ "source": "camera" })).unwrap();
        assert!(missing.recv().await.unwrap().unwrap_err().contains("has no camera"));
        assert!(session.watch("screen", None).is_none(), "the rest are read again and again");
        assert_eq!(*fake.asked.lock().unwrap(), ["listen microphone"]);
        let deaf = InterfaceSession(Arc::new(Fake { hardware: Hardware { speech_to_words: false, ..mac() }, ..Fake::default() }));
        let mut deaf = deaf.watch("hear", json!({ "source": "microphone" }).as_object()).unwrap();
        assert!(deaf.recv().await.unwrap().unwrap_err().contains("does not turn speech into words"));
    }

    /// A grey JPEG, and one with a little noise in it, as a camera would give the same view twice.
    fn view(grey: u8, noise: u8) -> Vec<u8> {
        let pixels = image::GrayImage::from_fn(64, 48, |x, y| image::Luma([grey.saturating_add(((x * 7 + y * 3) % 2) as u8 * noise)]));
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageLuma8(pixels).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
        jpeg
    }

    #[tokio::test(start_paused = true)]
    async fn followed_see_gives_an_image_when_the_view_changes() {
        let views = vec![view(100, 0), view(100, 2), view(100, 0), view(200, 0)];
        let fake = Arc::new(Fake { hardware: mac(), views: Mutex::new(views), ..Fake::default() });
        let session = InterfaceSession(fake);
        let mut seen = session.watch("see", json!({ "source": "display" }).as_object()).expect("see is watched");
        let first = seen.recv().await.unwrap().unwrap();
        assert!(matches!(&first[..], [block] if block.as_image().is_some()), "the view now, as an image");
        // The same view with a little noise, then the same again, is no change; another is.
        let next = tokio::time::timeout(Duration::from_secs(60), seen.recv()).await.expect("a change").unwrap().unwrap();
        let ContentBlock::Image(image) = &next[0] else { panic!("an image") };
        assert_eq!(image.data, base64::engine::general_purpose::STANDARD.encode(view(200, 0)));
        drop(seen); // nobody follows: it stops looking
    }

    #[test]
    fn a_call_is_said_in_words_and_never_what_it_says() {
        let mac = InterfaceSession(Arc::new(Fake { hardware: mac(), ..Fake::default() }));
        let about = |tool: &str, arguments: Value| mac.about(tool, arguments.as_object());
        assert_eq!(about("see", json!({ "source": "window", "app": "Notes" })).as_deref(), Some("a window of Notes"));
        assert_eq!(about("hear", json!({ "source": "microphone", "seconds": 10 })).as_deref(), Some("the microphone for 10 s"));
        assert_eq!(about("speak", json!({ "words": "a secret" })).as_deref(), Some("words, said aloud"));
        assert_eq!(about("click", json!({ "id": "3.2" })).as_deref(), Some("3.2 in Mail"));
        assert_eq!(about("screen", json!({})).as_deref(), Some("the apps it can use"));
    }
}
