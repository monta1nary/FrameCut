//! The window drawn without a screen, for the tests: what is where, by the
//! accessibility tree, and clicks on it.

use eframe::App as _;
use eframe::egui::{Pos2, Rect, Role, Vec2, accesskit, pos2};

use super::*;

pub struct Screen {
    pub app: App,
    ctx: egui::Context,
    frame: eframe::Frame,
    size: Vec2,
    time: f64,
    nodes: Vec<accesskit::Node>,
    _open: mpsc::Sender<framecut_core::instance::Command>,
}

/// Something on the screen: its rectangle and whether it can be used.
#[derive(Debug, Clone, Copy)]
pub struct Shown {
    pub rect: Rect,
    pub enabled: bool,
}

impl Screen {
    pub fn new(size: Vec2, config: Config) -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let (tx, rx) = mpsc::channel();
        // Nothing read from the disk or the network, no fades, and the
        // cache on this computer left as it is.
        let config = Config {
            show_browser: false,
            list_thumbs: false,
            check_updates: false,
            animations: false,
            cache_limit_mb: u32::MAX,
            ..config
        };
        let mut app = App::new(
            &cc,
            config,
            crate::Mode::Full,
            framecut_core::instance::Command::Focus,
            rx,
            false,
        );
        app.config_path = None;
        Self {
            app,
            ctx,
            frame: eframe::Frame::_new_kittest(),
            size,
            time: 0.0,
            nodes: Vec::new(),
            _open: tx,
        }
    }

    /// As if ffprobe had answered about a 1080p60 file with two tracks;
    /// there is no file and no ffmpeg behind it.
    pub fn open_video(&mut self) {
        let json = r#"{"streams":[
            {"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080,
             "avg_frame_rate":"60/1","r_frame_rate":"60/1","bit_rate":"8000000"},
            {"index":1,"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"48000"},
            {"index":2,"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"48000"}],
            "format":{"duration":"60","size":"60000000","bit_rate":"8000000"}}"#;
        let path = PathBuf::from("no such folder/clip.mp4");
        let info = framecut_core::probe::parse(json.as_bytes(), &path).unwrap();
        self.app.tools = Ok(FfTools {
            ffmpeg: "no-such-ffmpeg".into(),
            ffprobe: "no-such-ffprobe".into(),
        });
        let (generation, _) = self.app.openings.next();
        let (tx, rx) = mpsc::channel();
        tx.send((generation, Ok(info))).unwrap();
        self.app.opening = Some(Opening {
            path,
            rx,
            requested: Instant::now(),
            key: None,
        });
        self.draw();
        assert!(self.app.doc.is_some());
    }

    fn pass(&mut self, events: Vec<egui::Event>) {
        self.frame_after(0.1, events);
    }

    /// One frame, `secs` after the one before.
    pub fn frame_after(&mut self, secs: f64, events: Vec<egui::Event>) {
        self.time += secs;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_ui(input, |ui| app.ui(ui, frame));
        out.textures_delta.clear();
        if let Some(update) = out.platform_output.accesskit_update {
            self.nodes = update.nodes.into_iter().map(|(_, n)| n).collect();
        }
    }

    /// A few frames, until sizes settle.
    pub fn draw(&mut self) {
        for _ in 0..4 {
            self.pass(Vec::new());
        }
    }

    /// The press and release alone: the last frame is the one of the click.
    pub fn press(&mut self, at: Pos2) {
        self.pass(vec![egui::Event::PointerMoved(at)]);
        for pressed in [true, false] {
            self.pass(vec![egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
    }

    pub fn click(&mut self, at: Pos2) {
        self.press(at);
        self.pass(vec![egui::Event::PointerGone]);
        self.draw();
    }

    /// Tab; what has the keyboard after it.
    pub fn tab(&mut self) -> Option<Rect> {
        for pressed in [true, false] {
            self.frame_after(
                0.001,
                vec![egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        let id = self.ctx.memory(|m| m.focused())?;
        self.ctx.read_response(id).map(|r| r.rect)
    }

    /// Everything of a role that is called, or shows, `text`.
    pub fn all(&self, role: Role, text: &str) -> Vec<Shown> {
        self.nodes
            .iter()
            .filter(|n| n.role() == role && (n.label() == Some(text) || n.value() == Some(text)))
            .filter_map(|n| {
                let b = n.bounds()?;
                Some(Shown {
                    rect: Rect::from_min_max(
                        pos2(b.x0 as f32, b.y0 as f32),
                        pos2(b.x1 as f32, b.y1 as f32),
                    ),
                    enabled: !n.is_disabled(),
                })
            })
            .collect()
    }

    /// Where the lists, switches and buttons are.
    pub fn controls(&self) -> Vec<Rect> {
        self.nodes
            .iter()
            .filter(|n| !matches!(n.role(), Role::Link | Role::Label))
            .filter_map(|n| n.bounds())
            .map(|b| {
                Rect::from_min_max(
                    pos2(b.x0 as f32, b.y0 as f32),
                    pos2(b.x1 as f32, b.y1 as f32),
                )
            })
            .collect()
    }

    pub fn one(&self, role: Role, text: &str) -> Shown {
        let all = self.all(role, text);
        assert_eq!(all.len(), 1, "{role:?} «{text}»: {all:?}\n{}", self.dump());
        all[0]
    }

    pub fn dump(&self) -> String {
        self.nodes
            .iter()
            .map(|n| {
                format!(
                    "{:?} {:?} {:?} {:?}\n",
                    n.role(),
                    n.label(),
                    n.value(),
                    n.bounds()
                )
            })
            .collect()
    }
}
