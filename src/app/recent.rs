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

pub(super) struct Panel {
    luna: Luna,
    wake: u32,
    icons: HashMap<String, Vec<String>>,
    items: Vec<Item>,
    sel: usize,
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
            sel: 0,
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

    pub(super) fn poll(&mut self) {
        if let Some((v, failed)) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.rx = None;
            self.failed = failed || v.is_none();
            if let Some(v) = v {
                self.items = cards(&v, &self.icons);
                self.sel = self.sel.min(self.items.len().saturating_sub(1));
            }
        }
    }

    /// The last focus position is Close all, acting only on the displayed list.
    pub(super) fn key(&mut self, dx: i32, dy: i32, ok: bool, repeat: bool) -> bool {
        if self.rx.is_some() || self.items.is_empty() {
            return false;
        }
        let count = self.items.len();
        if dx != 0 {
            self.sel = self.sel.saturating_add_signed(dx as isize).min(count);
        } else if dy < 0 && !repeat && self.sel < count {
            self.request(vec![self.items[self.sel].id.clone()]);
        } else if ok {
            if self.sel == count {
                self.request(self.items.iter().map(|it| it.id.clone()).collect());
            } else {
                self.luna.launch(&self.items[self.sel]);
                return true;
            }
        }
        false
    }

    pub(super) fn draw(&mut self, g: &Gfx) {
        g.fill(
            BLACK,
            0.65,
            FRect {
                x: 0.0,
                y: 0.0,
                w: W,
                h: H,
            },
        );
        let y = H - 440.0;
        g.rounded(48.0, y, W - 96.0, 420.0, 28.0, PANEL, 1.0);
        let title = g.text(g.f_row, "Recent apps", 0);
        g.put(title.as_ref(), MARGIN, y + 24.0, TEXT, 1.0);
        let status = if self.rx.is_some() {
            "Working…"
        } else if self.failed {
            "Could not complete the request. Back to dismiss or retry."
        } else if self.items.is_empty() {
            "No recent apps"
        } else {
            "Left / Right: select   OK: open   Up: close app   Back: dismiss"
        };
        let hint = g.text(g.f_label, status, 0);
        g.put(hint.as_ref(), MARGIN, y + 370.0, DIM, 1.0);
        if self.items.is_empty() {
            return;
        }
        let start = self.sel.min(self.items.len() - 1).saturating_sub(3);
        for (i, it) in self.items.iter_mut().enumerate().skip(start).take(4) {
            it.focus = f32::from(i == self.sel);
            g.card(
                it,
                (320.0, 180.0),
                MARGIN + (i - start) as f32 * 360.0,
                y + 100.0,
                1.0,
                0.0,
            );
        }
        let selected = self.sel == self.items.len();
        let x = W - MARGIN - 180.0;
        g.rounded(x, y + 140.0, 180.0, 72.0, 24.0, if selected { WHITE } else { BG }, 1.0);
        let text = g.text(g.f_label, "Close all", 0);
        g.put(
            text.as_ref(),
            x + 26.0,
            y + 156.0,
            if selected { BLACK } else { TEXT },
            1.0,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
