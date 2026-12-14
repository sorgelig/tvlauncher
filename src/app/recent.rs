//! LG's recent-app history, presented by the launcher rather than LG Home.
use crate::data::{Item, Kind, Luna};
use crate::gfx::*;
use crate::sdl::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

const LIST: &str = "luna://com.webos.service.recent/listRecents";
const REMOVE: &str = "luna://com.webos.service.recent/removeRecent";
const RUNNING: &str = "luna://com.webos.applicationManager/running";
const CLOSE: &str = "luna://com.webos.applicationManager/closeByAppId";
const KILL: &str = "luna://com.palm.webappmanager/killApp";

const VISIBLE_CARDS: usize = 5;
const CARD_W: f32 = 288.0;
const CARD_H: f32 = 162.0;
const CARD_PITCH: f32 = 328.0;
const PANEL_TRAVEL: f32 = 440.0;
const SLIDE_SECONDS: f32 = 0.28;

/// A finite smoothstep transition, reversible from its current position.
#[derive(Default)]
struct Slide {
    progress: f32,
    closing: bool,
    ready: bool,
    fresh: bool,
}

impl Slide {
    /// Start only after the initial textures are prepared, never counting the loading time.
    fn arm(&mut self) {
        if !self.ready {
            self.ready = true;
            self.fresh = true;
        }
    }

    fn advance(&mut self, dt: f32) -> bool {
        if self.closing {
            self.progress = (self.progress - dt.min(0.05) / SLIDE_SECONDS).max(0.0);
            return self.progress > 0.0;
        }
        if !self.ready {
            return false;
        }
        if std::mem::take(&mut self.fresh) {
            return true;
        }
        let max_dt = if self.progress == 0.0 { 1.0 / 60.0 } else { 0.05 };
        self.progress = (self.progress + dt.min(max_dt) / SLIDE_SECONDS).min(1.0);
        self.progress < 1.0
    }

    fn visible(&self) -> f32 {
        self.progress * self.progress * (3.0 - 2.0 * self.progress)
    }

    fn finished(&self) -> bool {
        self.closing && self.progress == 0.0
    }
}

/// The focused card always belongs to the fully visible window.
fn window_start(count: usize, focus: usize) -> usize {
    focus
        .saturating_sub(VISIBLE_CARDS / 2)
        .min(count.saturating_sub(VISIBLE_CARDS))
}

/// Include the clipped neighbors on both sides while the window is moving.
fn visible_range(count: usize, scroll: f32) -> std::ops::Range<usize> {
    let pos = scroll / CARD_PITCH;
    let first = (pos.floor() as usize).saturating_sub(1);
    let last = (pos.ceil() as usize + VISIBLE_CARDS + 1).min(count);
    first.min(last)..last
}

fn safe(id: &str) -> bool {
    !id.is_empty()
        && !matches!(
            id,
            "com.webos.app.home" | "com.tvweb.home" | "org.sorgelig.tvlauncher.home" | "org.sorgelig.tvlauncher"
        )
}

fn reply(luna: &Luna, uri: &str, body: &str) -> Option<Value> {
    let v: Value = serde_json::from_slice(&luna.fetch_with(uri, body)).ok()?;
    (v["returnValue"].as_bool() == Some(true)).then_some(v)
}

fn running(luna: &Luna, id: &str) -> Option<bool> {
    let v = reply(luna, RUNNING, "{}")?;
    Some(
        v["running"]
            .as_array()?
            .iter()
            .any(|a| a["id"].as_str() == Some(id) || a["appId"].as_str() == Some(id)),
    )
}

fn stopped(luna: &Luna, id: &str) -> bool {
    for _ in 0..5 {
        if running(luna, id) == Some(false) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

fn close(luna: &Luna, id: &str) -> bool {
    if !safe(id) || !luna.root.is_empty() {
        return false;
    }
    if running(luna, id) != Some(false) {
        let _ = reply(luna, CLOSE, &json!({ "id": id }).to_string());
        if !stopped(luna, id) {
            let _ = reply(luna, KILL, &json!({ "appId": id }).to_string());
            if !stopped(luna, id) {
                return false;
            }
        }
    }
    reply(luna, REMOVE, &json!({ "appId": id }).to_string()).is_some()
}

fn cards(v: &Value, icons: &HashMap<String, Vec<String>>) -> Vec<Item> {
    let mut out = Vec::<Item>::new();
    for a in v["recentsAppList"].as_array().into_iter().flatten() {
        let Some(id) = a["appId"].as_str().filter(|id| safe(id)) else {
            continue;
        };
        if out.iter().any(|it| it.id == id) {
            continue;
        }
        let mut it = Item::new(id.into(), id.into(), Kind::App, a["title"].as_str().map(String::from));
        let image = ["cardSnapShotFilePath", "customImageFilePath", "splashBackground"]
            .iter()
            .filter_map(|k| a[*k].as_str())
            .find(|p| !p.is_empty() && std::path::Path::new(p).is_file());
        if let Some(p) = image {
            it.cover = true;
            it.icons.push(p.into());
        } else if let Some(paths) = icons.get(id) {
            it.icons.clone_from(paths);
        }
        out.push(it);
    }
    out
}

type Response = (Option<Value>, bool);

/// Static text textures: avoid font rasterization and texture uploads in every frame.
struct Labels {
    title: Option<Tex>,
    close: Option<Tex>,
    hints: [Option<Tex>; 5],
}

impl Labels {
    fn new(g: &Gfx) -> Self {
        Self {
            title: g.text(g.f_row, "Recent apps", 0),
            close: g.text(g.f_label, "Close all", 0),
            hints: [
                "Working…",
                "Could not complete the request. Back to dismiss or retry.",
                "No recent apps",
                "Up: return to apps   OK: close all   Back: dismiss",
                "Left / Right: select   OK: open   Up: close app   Down: close all   Back: dismiss",
            ]
            .map(|s| g.text(g.f_label, s, 0)),
        }
    }
}

/// Keep the carousel selection when the footer button receives focus.
#[derive(Default)]
struct Focus {
    app: usize,
    footer: bool,
}

impl Focus {
    /// True when the direction was used for navigation, not to close an app.
    fn navigate(&mut self, count: usize, dx: i32, dy: i32) -> bool {
        if count == 0 {
            return true;
        }
        if self.footer {
            if dy < 0 {
                self.footer = false;
            }
            return dx != 0 || dy != 0;
        }
        if dy > 0 {
            self.footer = true;
            return true;
        }
        if dx != 0 {
            self.app = self.app.saturating_add_signed(dx as isize).min(count - 1);
            return true;
        }
        false
    }
}

pub(super) struct Panel {
    luna: Luna,
    wake: u32,
    icons: HashMap<String, Vec<String>>,
    items: Vec<Item>,
    focus: Focus,
    scroll: f32,
    footer_focus: f32,
    slide: Slide,
    labels: Option<Labels>,
    launch_on_close: bool,
    rx: Option<Receiver<Response>>,
    failed: bool,
}

impl Panel {
    pub(super) fn new(luna: Luna, wake: u32, icons: HashMap<String, Vec<String>>) -> Self {
        let mut panel = Self {
            luna,
            wake,
            icons,
            items: vec![],
            focus: Focus::default(),
            scroll: 0.0,
            footer_focus: 0.0,
            slide: Slide::default(),
            labels: None,
            launch_on_close: false,
            rx: None,
            failed: false,
        };
        panel.request(vec![]);
        panel
    }

    fn request(&mut self, ids: Vec<String>) {
        let (tx, rx) = channel();
        let (luna, wake) = (self.luna.clone(), self.wake);
        self.rx = Some(rx);
        self.failed = false;
        std::thread::spawn(move || {
            let mut failed = false;
            for id in ids {
                failed |= !close(&luna, &id);
            }
            let _ = tx.send((reply(&luna, LIST, "{}"), failed));
            unsafe { SDL_PushEvent(&mut Event::new(wake)) };
        });
    }

    pub(super) fn busy(&self) -> bool {
        self.rx.is_some() && !self.slide.closing
    }

    pub(super) fn poll(&mut self, g: &Gfx) {
        if self.slide.closing {
            return;
        }
        if let Some((v, failed)) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.rx = None;
            self.failed = failed || v.is_none();
            if let Some(v) = v {
                self.items = cards(&v, &self.icons);
                self.focus.app = self.focus.app.min(self.items.len().saturating_sub(1));
                self.focus.footer = false;
                self.scroll = window_start(self.items.len(), self.focus.app) as f32 * CARD_PITCH;
                // Decode and upload the visible cards (including edge previews) while hidden.
                for i in visible_range(self.items.len(), self.scroll) {
                    let it = &mut self.items[i];
                    g.prepare_card(it);
                    if !self.slide.ready {
                        it.focus = f32::from(i == self.focus.app);
                    }
                }
            }
            if self.labels.is_none() {
                self.labels = Some(Labels::new(g));
            }
            self.slide.arm();
        }
    }

    /// Use the same scroll and focus easing as the Home rows.
    pub(super) fn animate(&mut self, dt: f32) -> bool {
        let target = window_start(self.items.len(), self.focus.app) as f32 * CARD_PITCH;
        let mut anim = self.slide.advance(dt);
        anim |= ease(&mut self.scroll, target, dt, 12.0);
        anim |= ease(&mut self.footer_focus, f32::from(self.focus.footer), dt, 14.0);
        for (i, it) in self.items.iter_mut().enumerate() {
            let active = !self.focus.footer && i == self.focus.app;
            anim |= ease(&mut it.focus, f32::from(active), dt, 14.0);
        }
        anim
    }

    pub(super) fn dismiss(&mut self) {
        self.slide.closing = true;
    }

    /// Stay modal until the panel has left the screen, then launch if requested.
    pub(super) fn finish(&self) -> bool {
        if !self.slide.finished() {
            return false;
        }
        if self.launch_on_close {
            self.luna.launch(&self.items[self.focus.app]);
        }
        true
    }

    /// Down enters the footer; Up returns to the same card before it can close an app.
    pub(super) fn key(&mut self, dx: i32, dy: i32, ok: bool, repeat: bool) {
        if self.slide.closing || self.slide.progress < 1.0 || self.rx.is_some() || self.items.is_empty() {
            return;
        }
        if self.focus.navigate(self.items.len(), dx, dy) {
            return;
        }
        if dy < 0 && !repeat {
            self.request(vec![self.items[self.focus.app].id.clone()]);
        } else if ok {
            if self.focus.footer {
                self.request(self.items.iter().map(|it| it.id.clone()).collect());
            } else {
                self.launch_on_close = true;
                self.dismiss();
            }
        }
    }

    pub(super) fn draw(&mut self, g: &Gfx) {
        let visible = self.slide.visible();
        if visible == 0.0 {
            return;
        }
        g.fill(
            BLACK,
            0.65 * visible,
            FRect {
                x: 0.0,
                y: 0.0,
                w: W,
                h: H,
            },
        );
        let y = H - PANEL_TRAVEL * visible;
        g.rounded(48.0, y, W - 96.0, 420.0, 28.0, PANEL, 1.0);
        let Some(labels) = &self.labels else { return };
        g.put(labels.title.as_ref(), MARGIN, y + 24.0, TEXT, 1.0);
        let status = if self.rx.is_some() {
            0
        } else if self.failed {
            1
        } else if self.items.is_empty() {
            2
        } else if self.focus.footer {
            3
        } else {
            4
        };
        let footer_y = y + 340.0;
        let button_w = 200.0;
        let button_h = 64.0;
        if let Some(h) = &labels.hints[status] {
            g.put(Some(h), MARGIN, footer_y + (button_h - h.h as f32) / 2.0, DIM, 1.0);
        }
        if self.items.is_empty() {
            return;
        }
        let count = self.items.len();
        let start = window_start(count, self.focus.app);
        let end = (start + VISIBLE_CARDS).min(count);
        // Center the five full cards when scrolling, leaving a 56px peek at either edge.
        let row_x = if count > VISIBLE_CARDS {
            (W - CARD_W - CARD_PITCH * (VISIBLE_CARDS - 1) as f32) / 2.0
        } else {
            MARGIN
        };
        let clip = Rect {
            x: 64,
            y: (y + 72.0) as i32,
            w: W as i32 - 128,
            h: 260,
        };
        let clipped = unsafe { SDL_RenderSetClipRect(g.ren, &clip) == 0 };
        let (range, scroll) = if clipped {
            (visible_range(count, self.scroll), self.scroll)
        } else {
            (start..end, start as f32 * CARD_PITCH)
        };
        // Match Home: draw inactive cards, then shrinking cards, then the focused card.
        for pass in 0..3 {
            for (i, it) in self.items.iter_mut().enumerate().take(range.end).skip(range.start) {
                let active = !self.focus.footer && i == self.focus.app;
                let own = if active { 2 } else { i32::from(it.focus > 0.01) };
                if own != pass {
                    continue;
                }
                g.card(
                    it,
                    (CARD_W, CARD_H),
                    row_x + i as f32 * CARD_PITCH - scroll,
                    y + 100.0,
                    1.0,
                    0.0,
                );
            }
        }
        if clipped {
            unsafe { SDL_RenderSetClipRect(g.ren, std::ptr::null()) };
        }
        let mix = |a: Color, b: Color| {
            let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * self.footer_focus) as u8;
            rgb(channel(a.r, b.r), channel(a.g, b.g), channel(a.b, b.b))
        };
        let x = W - MARGIN - button_w;
        g.rounded(x, footer_y, button_w, button_h, 24.0, mix(BG, WHITE), 1.0);
        if let Some(t) = &labels.close {
            g.put(
                Some(t),
                x + (button_w - t.w as f32) / 2.0,
                footer_y + (button_h - t.h as f32) / 2.0,
                mix(TEXT, BLACK),
                1.0,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slide_opens_and_reverses_without_jumping() {
        let mut slide = Slide::default();
        assert_eq!(slide.visible(), 0.0);
        assert!(!slide.finished());
        assert!(!slide.advance(0.1));
        assert_eq!(slide.visible(), 0.0);
        slide.arm();
        assert!(slide.advance(0.1));
        assert_eq!(slide.visible(), 0.0);
        for _ in 0..3 {
            assert!(slide.advance(1.0 / 60.0));
        }
        let before = slide.visible();
        assert!(before > 0.0 && before < 1.0);
        slide.closing = true;
        assert_eq!(slide.visible(), before);
        assert!(slide.advance(1.0 / 60.0));
        assert!(slide.visible() < before);
        for _ in 0..20 {
            slide.advance(1.0 / 60.0);
        }
        assert!(slide.finished());
        assert_eq!(slide.visible(), 0.0);

        let mut slide = Slide::default();
        slide.arm();
        for _ in 0..20 {
            slide.advance(1.0 / 60.0);
        }
        assert_eq!(slide.visible(), 1.0);
        assert!(!slide.advance(1.0 / 60.0));
        slide.closing = true;
        for _ in 0..20 {
            slide.advance(1.0 / 60.0);
        }
        assert!(slide.finished());
    }

    #[test]
    fn dismiss_before_preparation_finishes_stays_hidden() {
        let mut slide = Slide {
            closing: true,
            ..Slide::default()
        };
        assert!(!slide.advance(0.1));
        assert!(slide.finished());
        assert_eq!(slide.visible(), 0.0);
    }

    #[test]
    fn carousel_window_keeps_focus_fully_visible() {
        for count in 1..=30 {
            for focus in 0..count {
                let start = window_start(count, focus);
                assert!(start <= focus);
                assert!(focus < start + VISIBLE_CARDS);
                assert!(start <= count.saturating_sub(VISIBLE_CARDS));
            }
        }
        assert_eq!(window_start(0, 0), 0);
        assert_eq!(window_start(5, 4), 0);
        assert_eq!(window_start(9, 0), 0);
        assert_eq!(window_start(9, 4), 2);
        assert_eq!(window_start(9, 8), 4);
    }

    #[test]
    fn animated_window_keeps_entering_and_leaving_neighbors() {
        assert_eq!(visible_range(10, 0.0), 0..6);
        assert_eq!(visible_range(10, CARD_PITCH * 0.5), 0..7);
        assert_eq!(visible_range(10, CARD_PITCH * 2.0), 1..8);
        assert_eq!(visible_range(10, CARD_PITCH * 2.5), 1..9);
        assert_eq!(visible_range(10, CARD_PITCH * 5.0), 4..10);
        assert_eq!(visible_range(3, 0.0), 0..3);
        assert_eq!(visible_range(0, 0.0), 0..0);
    }

    #[test]
    fn footer_focus_preserves_app_selection() {
        let mut f = Focus::default();
        assert!(f.navigate(5, 1, 0));
        assert!(f.navigate(5, 1, 0));
        assert_eq!(f.app, 2);
        assert!(f.navigate(5, 0, 1));
        assert!(f.footer);
        assert!(f.navigate(5, 1, 0));
        assert_eq!(f.app, 2);
        assert!(f.navigate(5, 0, -1));
        assert!(!f.footer);
        assert_eq!(f.app, 2);
        assert!(!f.navigate(5, 0, -1));
        assert!(f.navigate(5, 1, 0));
        assert!(f.navigate(5, 1, 0));
        assert!(f.navigate(5, 1, 0));
        assert_eq!(f.app, 4);
        assert!(!f.footer);
        assert!(f.navigate(0, 0, 1));
    }

    #[test]
    fn recents_preserve_order_and_exclude_home() {
        let v = json!({"recentsAppList": [
            {"appId": "com.webos.app.home"},
            {"appId": "com.mydashboard.app", "title": "Smotrim"},
            {"appId": "org.sorgelig.tvlauncher.home"},
            {"appId": "com.webos.app.browser", "title": "Browser"},
            {"appId": "com.mydashboard.app"}
        ]});
        let list = cards(&v, &HashMap::new());
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].title, "Smotrim");
        assert_eq!(list[1].id, "com.webos.app.browser");
    }
}
