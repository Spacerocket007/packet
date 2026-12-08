//! "Make it faster": Packet's own Wi-Fi for a slow send to a phone.
//!
//! On weak mobile data (2G) Android sizes the phone's network buffers so small
//! that every transfer to it runs at 6-8 MB/s, even direct Wi-Fi; on a Wi-Fi
//! with a radar channel its radio switches back and forth. Once the phone uses
//! a Wi-Fi as its main network, neither happens. So Packet runs a Wi-Fi of its
//! own under a fixed name: the phone joins it once from a QR code (choosing
//! "Always" for a network without internet), later by itself or from the code
//! again, and the files go over it.

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

/// Sends of at least this much, with the Wi-Fi here on a radar channel, get
/// "Make it faster" offered before they start.
pub const BIG_SEND: u64 = 200_000_000;

/// The send to move to Packet's Wi-Fi.
#[derive(Clone, Debug)]
pub struct FasterTarget {
    /// The device's id in the list (its card), kept for the new send.
    pub id: String,
    pub name: String,
    pub files: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Waiting for the slow send to stop.
    Stopping,
    /// Starting Packet's Wi-Fi.
    Starting,
    /// Packet's Wi-Fi is up, waiting for the phone to join.
    Waiting,
    /// The send runs over Packet's Wi-Fi.
    Sending,
    /// Setting up a phone (from Preferences): it joined.
    Joined,
    /// Packet's Wi-Fi couldn't start.
    Failed,
}

/// One "Make it faster" (or the phone setup from Preferences), while it lasts.
pub struct Faster {
    /// Told apart from earlier ones, for their timers.
    pub session: u64,
    /// None: only setting up a phone.
    pub target: Option<FasterTarget>,
    pub phase: Phase,
    pub dialog: adw::AlertDialog,
    pub dialog_open: std::rc::Rc<std::cell::Cell<bool>>,
    pub status: gtk::Label,
    pub code_box: gtk::Box,
    /// The hotspot saw a phone join (it may not answer yet).
    pub on_wifi: bool,
    /// When it joined: a connection the phone takes in before Packet's Wi-Fi
    /// is its main network (about 8 s after joining) stays slow throughout.
    pub joined: Option<std::time::Instant>,
    /// Where the phone answered on Packet's Wi-Fi before that: the send goes
    /// there once the phone has settled.
    pub lan_addr: Option<String>,
    /// Called when it ends without the send going over Packet's Wi-Fi.
    pub on_abort: Option<Box<dyn FnOnce()>>,
}

/// How long a phone needs on Packet's Wi-Fi before it is its main network.
pub const SETTLE_SECS: u32 = 10;

/// Packet's Wi-Fi name and password: made once, then always the same, so a
/// phone that joined once knows it.
pub fn credentials(settings: &gio::Settings, device_name: &str) -> (String, String) {
    let mut name = settings.string("packet-wifi-name").to_string();
    let mut password = settings.string("packet-wifi-password").to_string();
    if name.is_empty() {
        // What the hotspot helper takes: letters, digits and "-", up to 32.
        let mut part: String = device_name
            .chars()
            .map(|c| if c.is_whitespace() { '-' } else { c })
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect();
        part = part.trim_matches('-').to_string();
        if part.is_empty() {
            part = random_alnum(4);
        }
        name = format!("Packet-{part}");
        name.truncate(32);
        _ = settings.set_string("packet-wifi-name", &name);
    }
    if password.len() < 8 {
        password = random_alnum(20);
        _ = settings.set_string("packet-wifi-password", &password);
    }
    (name, password)
}

/// Letters and digits only (from a random UUID: hex digits).
fn random_alnum(n: usize) -> String {
    let mut s = String::new();
    while s.len() < n {
        s.extend(
            glib::uuid_string_random()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric()),
        );
    }
    s.truncate(n);
    s
}

/// The phone joined Packet's Wi-Fi before (so it may join again by itself).
/// A join the hotspot saw counts too: it can't tell which phone it was.
pub fn knows_phone(settings: &gio::Settings, name: &str) -> bool {
    settings.boolean("packet-wifi-set-up")
        || settings
            .strv("packet-wifi-phones")
            .iter()
            .any(|n| n.as_str() == name)
}

pub fn remember_phone(settings: &gio::Settings, name: &str) {
    if name.is_empty() || knows_phone(settings, name) {
        return;
    }
    let mut names: Vec<String> = settings
        .strv("packet-wifi-phones")
        .iter()
        .map(|n| n.to_string())
        .collect();
    names.push(name.to_string());
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    _ = settings.set_strv("packet-wifi-phones", refs.as_slice());
}

/// What a phone camera reads as "join this Wi-Fi" (name and password are
/// letters, digits and "-" only: nothing to escape).
pub fn qr_text(name: &str, password: &str) -> String {
    format!("WIFI:T:WPA;S:{name};P:{password};;")
}

/// A QR code, black on white with a quiet zone, `size` pixels square.
pub fn qr_code(text: &str, size: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_width(size)
        .content_height(size)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    let code = match qrcode::QrCode::new(text.as_bytes()) {
        Ok(code) => code,
        Err(err) => {
            tracing::error!(%err, "Couldn't make the QR code");
            return area;
        }
    };
    let width = code.width();
    let colors = code.to_colors();
    area.set_draw_func(move |_, cr, w, h| {
        // 4 modules of quiet zone around it, as scanners expect.
        let modules = width as f64 + 8.0;
        let side = w.min(h) as f64;
        let module = (side / modules).floor().max(1.0);
        let drawn = module * modules;
        let x0 = ((w as f64 - drawn) / 2.0).floor();
        let y0 = ((h as f64 - drawn) / 2.0).floor();
        cr.set_antialias(gtk::cairo::Antialias::None);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.rectangle(x0, y0, drawn, drawn);
        _ = cr.fill();
        cr.set_source_rgb(0.0, 0.0, 0.0);
        for (i, color) in colors.iter().enumerate() {
            if *color == qrcode::Color::Dark {
                let x = (i % width) as f64 + 4.0;
                let y = (i / width) as f64 + 4.0;
                cr.rectangle(x0 + x * module, y0 + y * module, module, module);
            }
        }
        _ = cr.fill();
    });
    area
}

/// "about 45 s left", "about 3 min left".
pub fn about_left(secs: u64) -> String {
    if secs < 60 {
        formatx::formatx!(gettext("about {} s left"), secs).unwrap_or_default()
    } else {
        formatx::formatx!(gettext("about {} min left"), secs.div_ceil(60)).unwrap_or_default()
    }
}

/// The small "Why?" under a message, with one line for the case.
pub fn why(text: &str) -> gtk::Expander {
    let label = gtk::Label::builder()
        .label(text)
        .wrap(true)
        .xalign(0.0)
        .build();
    label.add_css_class("dim-label");
    gtk::Expander::builder()
        .label(gettext("Why?"))
        .child(&label)
        .build()
}

/// The "Why?" line for a slow send's cause.
pub fn why_text(cause: rqs_lib::SlowCause) -> String {
    match cause {
        rqs_lib::SlowCause::PhoneWeakSignal => gettext(
            "While your phone has a weak mobile signal, it takes in files slowly. This isn't \
            your data plan, just how Android handles it.",
        ),
        rqs_lib::SlowCause::PhoneOnRadarWifi => gettext(
            "Your phone's Wi-Fi uses a channel shared with radar, so your phone has to switch \
            back and forth.",
        ),
        rqs_lib::SlowCause::SlowLink => gettext(
            "The direct connection to your phone is slow, maybe because of the distance or a \
            busy channel.",
        ),
    }
}
