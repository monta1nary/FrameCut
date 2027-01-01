//! The window drawn without a screen, for the tests: what is where, by the
//! accessibility tree, and clicks on it.

use eframe::App as _;
use eframe::egui::{Pos2, Rect, Role, Vec2, accesskit, pos2};

use super::*;

/// A circle drawn: its middle, radius, fill, line and what cuts it off.
pub type Circle = (Pos2, f32, egui::Color32, egui::Stroke, Rect);

pub struct Screen {
    pub app: App,
    ctx: egui::Context,
    frame: eframe::Frame,
    size: Vec2,
    time: f64,
    nodes: Vec<accesskit::Node>,
    /// The rectangles of the last frame, with their corner radii.
    pub rects: Vec<(Rect, egui::CornerRadius)>,
    /// The outlines of the last frame: the rectangle, its line and what of
    /// it is not cut off.
    pub outlines: Vec<(Rect, egui::Stroke, Rect)>,
    /// The filled rectangles of the last frame.
    pub fills: Vec<(Rect, egui::Color32)>,
    /// The straight lines of the last frame that are seen whole.
    pub lines: Vec<([Pos2; 2], egui::Color32)>,
    /// The drawn lines and shapes of the last frame, icons among them: what
    /// each covers and its colour.
    pub drawn: Vec<(Rect, egui::Color32)>,
    /// The circles of the last frame.
    pub circles: Vec<Circle>,
    /// The mouse cursor asked for by the last frame.
    pub cursor: egui::CursorIcon,
    /// The texts drawn in the last frame, where they are and what of them
    /// is not cut off.
    pub texts: Vec<(String, Rect, Rect)>,
    /// How soon the last frame asked for the next one.
    pub next_frame: std::time::Duration,
    /// What other launches ask for.
    pub commands: mpsc::Sender<framecut_core::instance::Command>,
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
        app.log_dir = std::env::temp_dir().join("framecut-test-logs");
        // The check of this computer's video cards ends whenever it does, and
        // takes a line out of the panel then: its answer goes elsewhere.
        app.encoders = Arc::new(Mutex::new(Some(Known::default())));
        Self {
            app,
            ctx,
            frame: eframe::Frame::_new_kittest(),
            size,
            time: 0.0,
            nodes: Vec::new(),
            rects: Vec::new(),
            outlines: Vec::new(),
            fills: Vec::new(),
            lines: Vec::new(),
            circles: Vec::new(),
            drawn: Vec::new(),
            cursor: egui::CursorIcon::Default,
            texts: Vec::new(),
            next_frame: std::time::Duration::MAX,
            commands: tx,
        }
    }

    /// As if ffprobe had answered about a 1080p60 file with two tracks;
    /// there is no file and no ffmpeg behind it.
    pub fn open_video(&mut self) {
        self.open_video_of(60);
    }

    /// [`Self::open_video`] of another length.
    pub fn open_video_of(&mut self, seconds: u32) {
        self.open_video_at("no such folder/clip.mp4", seconds);
    }

    /// [`Self::open_video_of`] as the file `path`.
    pub fn open_video_at(&mut self, path: &str, seconds: u32) {
        let json = r#"{"streams":[
            {"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080,
             "avg_frame_rate":"60/1","r_frame_rate":"60/1","bit_rate":"8000000"},
            {"index":1,"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"48000"},
            {"index":2,"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"48000"}],
            "format":{"duration":"60","size":"60000000","bit_rate":"8000000"}}"#
            .replace("60\",\"size", &format!("{seconds}\",\"size"))
            .replace("60000000", &format!("{seconds}000000"));
        let path = PathBuf::from(path);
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
        // The file list comes from a thread too.
        for _ in 0..1000 {
            if !self.app.browser.loading() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.pass(Vec::new());
        }
        self.draw();
    }

    pub fn context(&self) -> egui::Context {
        self.ctx.clone()
    }

    pub fn pass(&mut self, events: Vec<egui::Event>) {
        self.frame_after(0.1, events);
    }

    /// What eframe does for a minimized window that asked for a frame: only
    /// the app's `logic`, without a pass. Returns what it told the window.
    pub fn minimized(&mut self, events: &[egui::ViewportEvent]) -> Vec<egui::ViewportCommand> {
        let mut input = egui::RawInput {
            focused: false,
            ..Default::default()
        };
        let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        window.minimized = Some(true);
        window.focused = Some(false);
        window.events = events.to_vec();
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_logic(&input, |ctx| app.logic(ctx, frame));
        out.viewport_commands
            .remove(&egui::ViewportId::ROOT)
            .unwrap_or_default()
    }

    /// One frame, `secs` after the one before.
    pub fn frame_after(&mut self, secs: f64, events: Vec<egui::Event>) {
        self.time += secs;
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let (app, frame) = (&mut self.app, &mut self.frame);
        app.raw_input_hook(&self.ctx, &mut input);
        let mut out = self.ctx.run_ui(input, |ui| {
            app.logic(ui.ctx(), frame);
            app.ui(ui, frame);
        });
        out.textures_delta.clear();
        self.cursor = out.platform_output.cursor_icon;
        self.next_frame = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        self.texts = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => {
                    let rect = t.visual_bounding_rect();
                    let text = t.galley.text().to_string();
                    Some((text, rect, rect.intersect(s.clip_rect)))
                }
                _ => None,
            })
            .collect();
        let boxes = || {
            out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) => Some((r, s.clip_rect)),
                _ => None,
            })
        };
        self.outlines = boxes()
            .filter(|(r, _)| !r.stroke.is_empty())
            .map(|(r, clip)| (r.rect, r.stroke, r.rect.intersect(clip)))
            .collect();
        self.fills = boxes()
            .filter(|(r, _)| r.fill != egui::Color32::TRANSPARENT)
            .map(|(r, _)| (r.rect, r.fill))
            .collect();
        self.lines = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::LineSegment { points, stroke }
                    if points.iter().all(|p| s.clip_rect.contains(*p)) =>
                {
                    Some((*points, stroke.color))
                }
                _ => None,
            })
            .collect();
        self.drawn = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Path(p) => match p.stroke.color {
                    _ if p.fill != egui::Color32::TRANSPARENT => {
                        Some((p.visual_bounding_rect(), p.fill))
                    }
                    egui::epaint::ColorMode::Solid(c) => Some((p.visual_bounding_rect(), c)),
                    _ => None,
                },
                egui::Shape::Circle(c) => {
                    let color = if c.fill == egui::Color32::TRANSPARENT {
                        c.stroke.color
                    } else {
                        c.fill
                    };
                    Some((c.visual_bounding_rect(), color))
                }
                _ => None,
            })
            .collect();
        self.circles = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Circle(c) => Some((c.center, c.radius, c.fill, c.stroke, s.clip_rect)),
                _ => None,
            })
            .collect();
        self.rects = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) => Some((r.rect, r.corner_radius)),
                _ => None,
            })
            .collect();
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

    /// A press so short that its release comes in the same frame: a touchpad's tap.
    pub fn tap(&mut self, at: Pos2) {
        self.pass(vec![egui::Event::PointerMoved(at)]);
        self.pass(vec![Self::button(at, true), Self::button(at, false)]);
        self.pass(vec![egui::Event::PointerGone]);
        self.draw();
    }

    pub fn click(&mut self, at: Pos2) {
        self.press(at);
        self.pass(vec![egui::Event::PointerGone]);
        self.draw();
    }

    /// The mouse comes to `at`; `down`: its button is pressed there, and let
    /// go elsewhere by the next [`Self::leave`].
    pub fn point(&mut self, at: Pos2, down: bool) {
        let mut events = vec![egui::Event::PointerMoved(at)];
        if down {
            events.push(Self::button(at, true));
        }
        self.pass(events);
        self.pass(Vec::new());
    }

    /// A key pressed and let go; the frame after it too.
    pub fn key(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            self.pass(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
    }

    pub fn leave(&mut self, down: bool) {
        let away = pos2(self.size.x - 1.0, self.size.y - 1.0);
        self.pass(vec![egui::Event::PointerMoved(away)]);
        if down {
            self.pass(vec![Self::button(away, false)]);
        }
        self.pass(vec![egui::Event::PointerGone]);
    }

    pub fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// The wheel over `at`, down to the end of what scrolls there.
    pub fn scroll_down(&mut self, at: Pos2) {
        self.scroll_by(at, 20_000.0);
    }

    /// The wheel over `at`, `down` points.
    pub fn scroll_by(&mut self, at: Pos2, down: f32) {
        self.pass(vec![
            egui::Event::PointerMoved(at),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -down),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        for _ in 0..20 {
            let before = self.words();
            self.pass(Vec::new());
            if self.words() == before {
                break;
            }
        }
        self.pass(vec![egui::Event::PointerGone]);
    }

    /// The icon at the left of `item`: where it is and its colour, the same
    /// in all its lines.
    pub fn icon_in(&self, item: Rect) -> (Rect, egui::Color32) {
        let within = |r: &Rect| item.expand(0.5).contains_rect(*r) && r.left() < item.left() + 30.0;
        let parts: Vec<_> = self.drawn.iter().filter(|(r, _)| within(r)).collect();
        let first = parts.first().unwrap_or_else(|| panic!("no icon in {item}"));
        assert!(parts.iter().all(|p| p.1 == first.1), "{parts:?}");
        let all = parts.iter().fold(first.0, |a, p| a.union(p.0));
        (all, first.1)
    }

    /// The texts and where they are; an empty one is nowhere.
    pub fn words(&self) -> Vec<(String, Rect)> {
        let some = self.texts.iter().filter(|x| !x.0.is_empty());
        some.map(|x| (x.0.clone(), x.1)).collect()
    }

    /// The names and places of the buttons on the screen.
    pub fn buttons(&self) -> Vec<(String, Rect)> {
        self.nodes
            .iter()
            .filter(|n| n.role() == Role::Button)
            .filter_map(|n| {
                let b = n.bounds()?;
                let rect = Rect::from_min_max(
                    pos2(b.x0 as f32, b.y0 as f32),
                    pos2(b.x1 as f32, b.y1 as f32),
                );
                Some((n.label().unwrap_or_default().to_string(), rect))
            })
            .collect()
    }

    /// Corner radii of what is drawn over `rect`, `out` wider on each side.
    pub fn corners(&self, rect: Rect, out: f32) -> Vec<egui::CornerRadius> {
        let rect = rect.expand(out);
        let same = |a: Pos2, b: Pos2| (a - b).abs().max_elem() <= 0.75;
        self.rects
            .iter()
            .filter(|(r, _)| same(r.min, rect.min) && same(r.max, rect.max))
            .map(|(_, c)| *c)
            .collect()
    }

    /// The smallest rectangle drawn around `inner` with corners of `radius`.
    pub fn around(&self, inner: Rect, radius: u8) -> Option<Rect> {
        self.rects
            .iter()
            .filter(|(r, c)| r.contains_rect(inner) && *c == egui::CornerRadius::same(radius))
            .map(|(r, _)| *r)
            .min_by(|a, b| a.area().total_cmp(&b.area()))
    }

    /// The window gets another size, in points.
    pub fn resize(&mut self, size: Vec2) {
        self.size = size;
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

    /// Everything that can be pressed or typed in, by its name, and where.
    pub fn places(&self) -> Vec<(String, Rect)> {
        let still = [
            Role::Button,
            Role::CheckBox,
            Role::ComboBox,
            Role::Link,
            Role::RadioButton,
            Role::Slider,
            Role::SpinButton,
            Role::TextInput,
        ];
        self.nodes
            .iter()
            .filter(|n| still.contains(&n.role()))
            .filter_map(|n| {
                let b = n.bounds()?;
                let rect = Rect::from_min_max(
                    pos2(b.x0 as f32, b.y0 as f32),
                    pos2(b.x1 as f32, b.y1 as f32),
                );
                let name = n.label().or(n.value()).unwrap_or_default();
                Some((format!("{:?} {name}", n.role()), rect))
            })
            .collect()
    }

    /// The cells of the switches and the items of the side lists.
    pub fn tabs(&self) -> Vec<(String, Rect)> {
        self.nodes
            .iter()
            .filter(|n| n.role() == Role::Tab)
            .filter_map(|n| {
                let b = n.bounds()?;
                let rect = Rect::from_min_max(
                    pos2(b.x0 as f32, b.y0 as f32),
                    pos2(b.x1 as f32, b.y1 as f32),
                );
                Some((n.label().unwrap_or_default().to_string(), rect))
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
