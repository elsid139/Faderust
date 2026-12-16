//! The window of `faderust-send`: pick a computer, pair once with its code,
//! pick the microphone, press start.

use cpal::traits::HostTrait;
use cpal::Device;
use iced::widget::{button, column, pick_list, row, text, text_input};
use iced::{Color, Element, Length, Task, Theme};

use crate::link::{self, Found};
use crate::{device_name, open};

/// What the window shows and does.
#[derive(Default)]
pub struct Sender {
    devices: Vec<String>,
    device: Option<String>,
    found: Vec<Found>,
    saved: Vec<(String, String, String)>,
    computer: Option<String>,
    code: String,
    /// An address typed by hand (optional), searched in addition.
    address: String,
    searching: bool,
    stream: Option<cpal::Stream>,
    /// Counts the streams started, so the end of an old one is ignored.
    generation: u32,
    status: String,
}

#[derive(Debug, Clone)]
pub enum Message {
    Search,
    Searched(Result<Vec<Found>, String>),
    Device(String),
    Computer(String),
    Code(String),
    Address(String),
    Start,
    Paired(Result<(String, String, String), String>),
    Stop,
    Ended(u32, String),
}

pub fn run() -> Result<(), String> {
    iced::application(boot, update, view)
        .title("Faderust Sender")
        .theme(theme)
        .window_size((440.0, 400.0))
        .run()
        .map_err(|e| e.to_string())
}

/// The Faderust look: black ground, orange accent, signal green for "ok".
fn theme(_: &Sender) -> Theme {
    let rgb = |r: u8, g: u8, b: u8| Color::from_rgb8(r, g, b);
    Theme::custom(
        "Faderust".to_string(),
        iced::theme::Palette {
            background: Color::BLACK,
            text: rgb(236, 238, 241),
            primary: rgb(0xff, 0x8a, 0x1f),
            success: rgb(0x00, 0xe6, 0x76),
            warning: rgb(226, 177, 60),
            danger: rgb(224, 82, 75),
        },
    )
}

fn boot() -> (Sender, Task<Message>) {
    let host = cpal::default_host();
    let devices: Vec<String> = host
        .input_devices()
        .map(|list| list.map(|d| device_name(&d)).collect())
        .unwrap_or_default();
    let device = host.default_input_device().map(|d| device_name(&d));
    let state = Sender {
        devices,
        device,
        saved: link::saved(),
        status: "Suche Faderust im Netz …".into(),
        searching: true,
        ..Sender::default()
    };
    (state, Task::done(Message::Search))
}

fn update(s: &mut Sender, m: Message) -> Task<Message> {
    match m {
        Message::Search => {
            s.searching = true;
            let extra = s.address.trim().parse::<std::net::IpAddr>().ok();
            Task::perform(async move { link::search(extra) }, Message::Searched)
        }
        Message::Address(a) => {
            s.address = a;
            Task::none()
        }
        Message::Searched(res) => {
            s.searching = false;
            match res {
                Ok(found) => {
                    s.status = if found.is_empty() {
                        "Faderust nicht gefunden. Ist der Netzwerk-Eingang dort eingerichtet?"
                            .into()
                    } else {
                        "Bereit.".into()
                    };
                    if s.computer.is_none() {
                        s.computer = found.first().map(|f| f.name.clone());
                    }
                    s.found = found;
                }
                Err(e) => s.status = e,
            }
            Task::none()
        }
        Message::Device(d) => {
            s.device = Some(d);
            Task::none()
        }
        Message::Computer(c) => {
            s.computer = Some(c);
            Task::none()
        }
        Message::Code(c) => {
            s.code = c.chars().filter(char::is_ascii_digit).take(6).collect();
            Task::none()
        }
        Message::Start => start(s),
        Message::Paired(res) => match res {
            Ok((computer, token, key)) => {
                let _ = link::save(&computer, &token, &key);
                s.saved = link::saved();
                s.code.clear();
                s.status = format!("Gekoppelt mit \"{computer}\".");
                start(s)
            }
            Err(e) => {
                s.status = e;
                Task::none()
            }
        },
        Message::Stop => {
            s.stream = None;
            s.status = "Gestoppt.".into();
            Task::none()
        }
        Message::Ended(gen, e) => {
            if gen == s.generation {
                s.stream = None;
                s.status = if e.is_empty() {
                    "Gestoppt.".into()
                } else {
                    format!("Gestoppt: {e}")
                };
            }
            Task::none()
        }
    }
}

/// Starts sending: with the saved pairing at once, otherwise pairs first.
fn start(s: &mut Sender) -> Task<Message> {
    let Some(computer) = s.computer.clone() else {
        s.status = "Kein Rechner gewählt.".into();
        return Task::none();
    };
    let Some(found) = s.found.iter().find(|f| f.name == computer).cloned() else {
        s.status = "Der Rechner antwortet nicht. Erneut suchen?".into();
        return Task::none();
    };
    if let Some((_, token, key)) = s.saved.iter().find(|(c, _, _)| *c == computer).cloned() {
        return begin(s, found, token, key);
    }
    if s.code.len() != 6 {
        s.status = format!("Koppeln: Code von \"{computer}\" eingeben (6 Ziffern).");
        return Task::none();
    }
    let code = s.code.clone();
    s.status = "Koppeln …".into();
    Task::perform(
        async move {
            let (token, key) = link::pair(found.ip, &computer, &code, &link::own_name())?;
            Ok((computer, token, key))
        },
        Message::Paired,
    )
}

fn begin(s: &mut Sender, found: Found, token: String, key: String) -> Task<Message> {
    let host = cpal::default_host();
    let Some(device): Option<Device> = s
        .device
        .as_deref()
        .and_then(|name| host.input_devices().ok()?.find(|d| device_name(d) == name))
        .or_else(|| host.default_input_device())
    else {
        s.status = "Kein Eingangsgerät gefunden.".into();
        return Task::none();
    };
    let addr = std::net::SocketAddr::new(found.ip, faderust_engine::net::PORT);
    match open(&device, addr, token, key) {
        Ok((stream, errors)) => {
            s.stream = Some(stream);
            s.generation += 1;
            s.status = format!("Sendet an \"{}\".", found.name);
            let gen = s.generation;
            Task::perform(
                async move { (gen, errors.recv().unwrap_or_default()) },
                |(gen, e)| Message::Ended(gen, e),
            )
        }
        Err(e) => {
            s.status = e;
            Task::none()
        }
    }
}

fn view(s: &Sender) -> Element<'_, Message> {
    let computers: Vec<String> = s.found.iter().map(|f| f.name.clone()).collect();
    let stream_button = if s.stream.is_some() {
        button("Stopp").on_press(Message::Stop)
    } else {
        button("Start").on_press(Message::Start)
    };
    let need_code = s
        .computer
        .as_ref()
        .is_some_and(|c| !s.saved.iter().any(|(n, _, _)| n == c));
    let mut body = column![
        text("Ton an Faderust senden").size(20),
        row![
            text("Mikrofon").width(90),
            pick_list(s.devices.clone(), s.device.clone(), Message::Device).width(Length::Fill),
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center),
        row![
            text("Rechner").width(90),
            pick_list(computers, s.computer.clone(), Message::Computer).width(Length::Fill),
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center),
    ]
    .spacing(12);
    if need_code {
        body = body.push(
            row![
                text("Code").width(90),
                text_input("6 Ziffern aus Faderust", &s.code)
                    .on_input(Message::Code)
                    .width(Length::Fill),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center),
        );
    }
    body = body.push(
        row![
            text("IP").width(90),
            text_input("z. B. 192.168.1.20", &s.address)
                .on_input(Message::Address)
                .width(Length::Fill),
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center),
    );
    let search = if s.searching {
        text("suche …")
    } else {
        text("")
    };
    body = body
        .push(
            row![
                stream_button,
                button("Erneut suchen").on_press(Message::Search),
                search
            ]
            .spacing(8),
        )
        .push(text(s.status.clone()).size(14));
    body.padding(20).spacing(12).into()
}
