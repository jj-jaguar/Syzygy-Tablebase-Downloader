use super::{Desk, Message, PAGE_SIZE, Page, RunState};
use iced::theme::Palette;
use iced::widget::{
    button, checkbox, column, container, opaque, progress_bar, row, rule, scrollable, space, stack,
    text, text_input,
};
use iced::{Border, Color, Element, Fill, Font, Length, Theme, font};
use syzygy_manager::catalog::{Generation, Kind, Mirror};
use syzygy_manager::jobs::{Mode, ResultKind};
use syzygy_manager::storage::Presence;
use syzygy_manager::transfer::Stage;
use syzygy_manager::{VERSION, bytes, eta, exact_bytes};

const BG: Color = Color::from_rgb8(11, 16, 25);
const NAV: Color = Color::from_rgb8(15, 23, 36);
const CARD: Color = Color::from_rgb8(19, 28, 44);
const LINE: Color = Color::from_rgb8(42, 57, 78);
const FIELD: Color = Color::from_rgb8(11, 19, 31);
const TOP: Color = Color::from_rgb8(23, 43, 61);
const ACTIVE: Color = Color::from_rgb8(33, 59, 78);
const LIGHT: Color = Color::from_rgb8(238, 245, 255);
const SOFT: Color = Color::from_rgb8(165, 184, 209);
const TEAL: Color = Color::from_rgb8(112, 220, 220);
const GREEN: Color = Color::from_rgb8(134, 232, 173);
const AMBER: Color = Color::from_rgb8(255, 207, 135);
const RED: Color = Color::from_rgb8(255, 163, 165);
const BOLD: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};

fn border(radius: f32, color: Color) -> Border {
    Border {
        color,
        width: 1.0,
        radius: radius.into(),
    }
}

fn card(_t: &Theme) -> container::Style {
    container::Style::default()
        .background(CARD)
        .border(border(12., LINE))
        .color(LIGHT)
}

fn header_style(_t: &Theme) -> container::Style {
    container::Style::default()
        .background(TOP)
        .border(border(12., ACTIVE))
        .color(LIGHT)
}

fn flat(_t: &Theme) -> container::Style {
    container::Style::default().background(BG)
}

fn banner(text_content: impl Into<String>) -> Element<'static, Message> {
    container(text(text_content.into()).size(14).color(AMBER))
        .width(Fill)
        .padding([9, 14])
        .style(card)
        .into()
}

fn tag<'a>(content: impl Into<String>, color: Color) -> iced::widget::Text<'a> {
    text(content.into()).size(12).font(BOLD).color(color)
}

fn muted<'a>(content: impl Into<String>) -> iced::widget::Text<'a> {
    text(content.into()).color(SOFT).size(14)
}

fn title<'a>(content: impl Into<String>, size: u32) -> iced::widget::Text<'a> {
    text(content.into()).color(LIGHT).size(size).font(BOLD)
}

fn label(kind: ResultKind) -> Color {
    match kind {
        ResultKind::Verified | ResultKind::Installed => GREEN,
        ResultKind::Failed | ResultKind::Invalid => RED,
        ResultKind::Partial | ResultKind::Unreadable => AMBER,
        ResultKind::Missing => SOFT,
    }
}

fn button_style(
    _theme: &Theme,
    status: button::Status,
    primary: bool,
    selected: bool,
) -> button::Style {
    let (bg, fg, edge) = match (status, primary, selected) {
        (button::Status::Disabled, _, _) => (NAV, SOFT.scale_alpha(0.65), LINE),
        (button::Status::Hovered, true, _) => (Color::from_rgb8(158, 238, 232), BG, TEAL),
        (button::Status::Pressed, true, _) => (Color::from_rgb8(95, 188, 192), BG, TEAL),
        (_, true, _) => (TEAL, BG, TEAL),
        (button::Status::Hovered | button::Status::Pressed, false, _) => {
            (ACTIVE, LIGHT, TEAL.scale_alpha(0.65))
        }
        (_, false, true) => (ACTIVE, TEAL, TEAL.scale_alpha(0.65)),
        _ => (CARD, LIGHT, LINE),
    };
    button::Style {
        background: Some(bg.into()),
        text_color: fg,
        border: border(8., edge),
        ..button::Style::default()
    }
}

fn action<'a>(
    text_value: impl Into<String>,
    msg: Option<Message>,
    primary: bool,
    selected: bool,
) -> iced::widget::Button<'a, Message> {
    button(
        text(text_value.into())
            .size(14)
            .font(if primary || selected {
                BOLD
            } else {
                Font::DEFAULT
            }),
    )
    .padding([9, 13])
    .style(move |t, s| button_style(t, s, primary, selected))
    .on_press_maybe(msg)
}

fn input<'a>(
    placeholder: &str,
    value: &str,
    bind: Option<impl Fn(String) -> Message + 'a>,
) -> iced::widget::TextInput<'a, Message> {
    let field = text_input(placeholder, value)
        .size(15)
        .padding([9, 13])
        .style(|_, status| {
            let focused = matches!(status, text_input::Status::Focused { .. });
            text_input::Style {
                background: FIELD.into(),
                border: border(8., if focused { TEAL } else { LINE }),
                icon: SOFT,
                placeholder: SOFT,
                value: LIGHT,
                selection: ACTIVE,
            }
        });
    if let Some(f) = bind {
        field.on_input(f)
    } else {
        field
    }
}

fn detail_line<'a>(name: &str, value: String, accent: Color) -> Element<'a, Message> {
    container(
        column![
            tag(name, SOFT),
            text(value).size(16).color(accent).font(BOLD)
        ]
        .spacing(4),
    )
    .padding([10, 14])
    .width(Fill)
    .style(card)
    .into()
}

fn bar(value: f32) -> iced::widget::ProgressBar<'static> {
    progress_bar(0.0..=1.0, value.clamp(0.0, 1.0))
        .girth(9)
        .style(|_| progress_bar::Style {
            background: FIELD.into(),
            bar: TEAL.into(),
            border: border(5., LINE),
        })
}

impl Desk {
    pub fn theme(&self) -> Theme {
        Theme::custom(
            "Syzygy Slate",
            Palette {
                background: BG,
                text: LIGHT,
                primary: TEAL,
                success: GREEN,
                warning: AMBER,
                danger: RED,
            },
        )
    }

    fn sidebar(&self) -> Element<'_, Message> {
        let brand = row![
            container(text("S").size(23).font(BOLD).color(BG))
                .center(38)
                .style(|_| container::Style::default()
                    .background(TEAL)
                    .border(border(10., TEAL))),
            column![title("Syzygy", 18), tag("TABLEBASE MANAGER", SOFT)].spacing(3),
        ]
        .spacing(10)
        .align_y(iced::Alignment::Center);
        let nav_button = |label, tab| {
            action(label, Some(Message::Navigate(tab)), false, self.page == tab).width(Fill)
        };
        let active = self.history.as_ref().map_or_else(
            || ("Ready", GREEN),
            |h| {
                let paint = match h.status {
                    RunState::Complete => GREEN,
                    RunState::Paused | RunState::Incomplete | RunState::Cancelled => AMBER,
                    _ => TEAL,
                };
                (h.status.label(), paint)
            },
        );
        let mut menu = column![
            brand,
            space().height(9),
            tag("WORKSPACE", SOFT),
            nav_button("Library", Page::Library),
            nav_button("Transfers", Page::Transfers),
            nav_button("Settings & support", Page::Settings),
            space().height(Fill),
            container(
                column![tag("SESSION", SOFT), title(active.0, 15).color(active.1)].spacing(6)
            )
            .padding([10, 11])
            .width(Fill)
            .style(card),
            tag(format!("V{VERSION}   ·   RUST"), SOFT),
        ]
        .spacing(10)
        .padding([21, 14]);
        if self.new_release.is_some() {
            menu = menu.push(
                action(
                    "New release",
                    Some(Message::Navigate(Page::Settings)),
                    false,
                    true,
                )
                .width(Fill),
            );
        }
        container(menu)
            .height(Fill)
            .width(if self.compact() { 156 } else { 182 })
            .style(|_| {
                container::Style::default()
                    .background(NAV)
                    .border(border(0., LINE))
            })
            .into()
    }

    fn hero<'a>(&self, kicker: &str, heading: &str, desc: &str) -> Element<'a, Message> {
        container(column![tag(kicker, TEAL), title(heading, 31), muted(desc)].spacing(5))
            .padding([15, 19])
            .width(Fill)
            .style(header_style)
            .into()
    }

    fn library(&self) -> Element<'_, Message> {
        let shown = self.filter();
        let show_count = shown.len();
        let start = (self.page_index * PAGE_SIZE).min(show_count);
        let end = (start + PAGE_SIZE).min(show_count);
        let sub = self.selected.len();
        let editing = !self.busy() && !self.paused();
        let can_verify = editing && sub != 0 && self.base().is_some();
        let can_fetch = can_verify && self.inventory.is_some();
        let bytes_of_selection = self
            .tables
            .iter()
            .filter(|t| self.selected.contains(t.name))
            .map(|t| t.size)
            .sum();
        let extra = self.inventory.as_ref().map(|inv| {
            self.tables
                .iter()
                .filter(|t| self.selected.contains(t.name))
                .map(|t| inv.remaining.get(t.name).copied().unwrap_or(t.size))
                .sum::<u64>()
        });
        let disk_label = self.inventory.as_ref().map_or_else(
            || {
                if self.root.trim().is_empty() {
                    "Choose your library".into()
                } else {
                    "Checking drive…".into()
                }
            },
            |inv| bytes(inv.free),
        );
        let logo = self.hero(
            "01  /  LIBRARY",
            "Tablebase library",
            "Find a chess ending, choose a mirror, and keep only verified data.",
        );
        let folder_strip = container(
            column![
                row![
                    tag("LIBRARY FOLDER", SOFT),
                    space().width(Fill),
                    if self.rescanning.is_some() {
                        tag("SCANNING", TEAL)
                    } else {
                        tag("LOCAL STORAGE", TEAL)
                    }
                ]
                .align_y(iced::Alignment::Center),
                row![
                    input(
                        "Choose or type a folder path",
                        &self.root,
                        editing.then_some(Message::Path)
                    )
                    .width(Fill),
                    action("Browse…", editing.then_some(Message::Browse), false, false),
                    action(
                        "Rescan",
                        (editing && self.base().is_some()).then_some(Message::Refresh),
                        false,
                        false
                    ),
                ]
                .spacing(7),
            ]
            .spacing(7),
        )
        .width(Fill)
        .padding([11, 13])
        .style(card);
        let stats = row![
            detail_line(
                "SELECTED DATA",
                format!("{sub} files · {}", bytes(bytes_of_selection)),
                LIGHT
            ),
            detail_line(
                "ADDITIONAL SPACE",
                extra.map_or("—".into(), bytes),
                if self
                    .inventory
                    .as_ref()
                    .zip(extra)
                    .is_some_and(|(i, n)| i.free < n)
                {
                    AMBER
                } else {
                    TEAL
                }
            ),
            detail_line("DRIVE FREE", disk_label, LIGHT)
        ]
        .spacing(8);
        let generations = row(Generation::ALL.iter().map(|g| {
            action(
                g.display(),
                Some(Message::Generation(*g)),
                false,
                *g == self.generation,
            )
            .into()
        }))
        .spacing(6);
        let formats = row(Kind::ALL
            .iter()
            .map(|k| action(k.label(), Some(Message::Format(*k)), false, *k == self.kind).into()))
        .spacing(6);
        let search = row![
            input(
                "Search by material, e.g. KQvK",
                &self.query,
                Some(Message::Query)
            )
            .width(Fill),
            action(
                format!("Select results ({show_count})"),
                (show_count > 0).then_some(Message::SelectResults),
                false,
                false
            ),
            action(
                "Clear",
                (sub != 0).then_some(Message::ClearResults),
                false,
                false
            ),
        ]
        .spacing(7);
        let table_header = row![
            tag("TABLE", SOFT).width(Length::FillPortion(3)),
            tag("TYPE", SOFT).width(54),
            tag("BYTES", SOFT).width(100),
            tag("LIBRARY STATE", SOFT).width(Length::FillPortion(2))
        ]
        .spacing(12);
        let mut table = column![
            container(table_header).padding([6, 9]).width(Fill),
            rule::horizontal(1)
        ]
        .spacing(2);
        for (i, &t) in shown[start..end].iter().enumerate() {
            let presence = self
                .inventory
                .as_ref()
                .and_then(|inv| inv.presence.get(t.name));
            let (status, color, tooltip) = if let Some((r, detail)) = self.results.get(t.name) {
                (r.label(), label(*r), Some(detail.to_owned()))
            } else {
                match presence {
                    Some(p @ Presence::Partial(n)) => {
                        (p.label(), AMBER, Some(format!("{} saved", exact_bytes(*n))))
                    }
                    Some(Presence::Unreadable(e)) => ("Cannot read", AMBER, Some(e.clone())),
                    Some(p) => (p.label(), SOFT, None),
                    None => ("—", SOFT, None),
                }
            };
            let status = text(status)
                .color(color)
                .size(13)
                .width(Length::FillPortion(2));
            let status: Element<'_, Message> = if let Some(tip) = tooltip {
                iced::widget::tooltip(
                    status,
                    container(muted(tip)).padding(8).style(card),
                    iced::widget::tooltip::Position::Top,
                )
                .into()
            } else {
                status.into()
            };
            let line = row![
                checkbox(self.selected.contains(t.name))
                    .label(t.name)
                    .size(17)
                    .text_size(14)
                    .on_toggle(move |on| Message::Toggle(t.name, on))
                    .width(Length::FillPortion(3)),
                tag(
                    t.kind.label(),
                    if t.kind == Kind::Wdl { TEAL } else { AMBER }
                )
                .width(54),
                text(bytes(t.size)).size(13).color(SOFT).width(100),
                status,
            ]
            .align_y(iced::Alignment::Center)
            .spacing(12);
            table = table.push(container(line).padding([5, 9]).width(Fill).style(move |_| {
                container::Style::default().background(if i % 2 == 0 { FIELD } else { CARD })
            }));
        }
        if shown.is_empty() {
            table = table.push(
                container(muted("No tables match these filters."))
                    .center_x(Fill)
                    .padding(20),
            );
        }
        let pager = row![
            checkbox(self.only_selected)
                .label("Show selected only")
                .text_size(13)
                .size(15)
                .on_toggle(Message::OnlySelected),
            space().width(Fill),
            action(
                "‹",
                (start > 0).then_some(Message::PagePrevious),
                false,
                false
            ),
            muted(if end > 0 {
                format!("{}–{} of {show_count}", start + 1, end)
            } else {
                "0 results".into()
            }),
            action(
                "›",
                (end < show_count).then_some(Message::PageNext),
                false,
                false
            ),
        ]
        .spacing(7)
        .align_y(iced::Alignment::Center);
        let filter_buttons: Element<'_, Message> = if self.compact() {
            column![generations, formats].spacing(6).into()
        } else {
            row![generations, space().width(Fill), formats]
                .spacing(8)
                .into()
        };
        let catalog = container(column![filter_buttons, search, pager, table].spacing(9))
            .width(Fill)
            .padding(11)
            .style(card);
        let mut body = column![logo, folder_strip, stats].spacing(10);
        if let Some(inv) = &self.inventory {
            let detail = format!(
                "Free: {}.{}",
                exact_bytes(inv.free),
                extra
                    .filter(|_| sub != 0)
                    .map_or_else(String::new, |n| format!(
                        " Additional (estimate): {}.",
                        exact_bytes(n),
                    ))
            );
            body = body.push(muted(detail).size(12));
        }
        if let Some(note) = &self.notice {
            body = body.push(banner(note));
        }
        body = body.push(catalog);
        let mirrors = column![
            tag("SOURCE MIRROR", SOFT),
            row(Mirror::ALL.into_iter().map(|m| action(
                m.label(),
                (!self.busy()).then_some(Message::Mirror(m)),
                false,
                self.mirror == m
            )
            .into()))
            .spacing(5)
        ]
        .spacing(5);
        let actions = row![
            action(
                "Verify offline",
                can_verify.then_some(Message::Start(Mode::Verify)),
                false,
                false
            ),
            action(
                "Repair",
                can_fetch.then_some(Message::Start(Mode::Repair)),
                false,
                false
            ),
            action(
                "Download / Resume",
                can_fetch.then_some(Message::Start(Mode::Download)),
                true,
                false
            ),
        ]
        .spacing(7);
        let footer: Element<'_, Message> = if self.compact() {
            column![mirrors, actions.wrap()].spacing(7).into()
        } else {
            row![mirrors, space().width(Fill), actions]
                .align_y(iced::Alignment::End)
                .spacing(7)
                .into()
        };
        column![
            scrollable(body).height(Fill),
            container(footer).padding([9, 12]).width(Fill).style(card),
        ]
        .spacing(9)
        .height(Fill)
        .into()
    }

    fn transfers(&self) -> Element<'_, Message> {
        let layout = self.hero(
            "02  /  TRANSFERS",
            "Queue & activity",
            "Follow the current file, overall queue, and verified results.",
        );
        let Some(h) = &self.history else {
            return column![
                layout,
                container(
                    column![
                        title("No transfer yet", 22),
                        muted("Select a few tables from the Library to download or verify."),
                        action(
                            "Go to library",
                            Some(Message::Navigate(Page::Library)),
                            true,
                            false
                        ),
                    ]
                    .spacing(13)
                )
                .width(Fill)
                .padding(27)
                .style(card)
            ]
            .spacing(11)
            .into();
        };
        let queue_total = h.job.tables.len();
        let queue_done = h.checks.len();
        let status_color = match h.status {
            RunState::Complete => GREEN,
            RunState::Cancelled | RunState::Paused | RunState::Incomplete => AMBER,
            _ => TEAL,
        };
        let mut now = column![
            row![
                tag(h.status.label(), status_color),
                space().width(Fill),
                tag(h.job.mode.label(), SOFT),
            ]
            .align_y(iced::Alignment::Center),
            title(
                if let Some(p) = &h.progress {
                    p.name.to_owned()
                } else {
                    format!("{} selection", h.job.mode.label())
                },
                23
            ),
        ]
        .spacing(9);
        if let Some(p) = &h.progress {
            let stage = match p.stage {
                Stage::Checking => "Checking SHA-256",
                Stage::Downloading => "Receiving from mirror",
                Stage::Retrying => "Retry delay",
            };
            let n = p.done as f32 / p.total.max(1) as f32;
            now = now
                .push(
                    row![
                        muted(format!("{stage} · {} / {}", bytes(p.done), bytes(p.total))),
                        space().width(Fill),
                        tag(format!("{:.1}%", n * 100.), TEAL)
                    ]
                    .align_y(iced::Alignment::Center),
                )
                .push(bar(n));
            now = now.push(
                row![
                    detail_line(
                        "TRANSFER RATE",
                        p.speed
                            .map_or("—".into(), |s| format!("{}/s", bytes(s as u64))),
                        LIGHT
                    ),
                    detail_line("FILE ETA", p.file_eta.map_or("—".into(), eta), TEAL),
                    detail_line("QUEUE ETA*", p.queue_eta.map_or("—".into(), eta), TEAL),
                ]
                .spacing(8),
            );
            if p.queue_eta.is_some() {
                now = now.push(
                    muted("* Transfer-time estimate; excludes hashing and retries.").size(12),
                );
            }
        } else if h.status == RunState::Paused {
            now = now.push(muted(
                "Saved to .part. The drive lock is released; switch mirrors or resume when ready.",
            ));
        } else if h.status == RunState::Cancelled {
            now = now.push(muted(
                "Stopped. Verified files are kept, and incomplete files remain resumable.",
            ));
        } else if h.status == RunState::Pausing || h.status == RunState::Cancelling {
            now = now.push(muted("Waiting for the current I/O to finish and saving the partial. This can take a few seconds."));
        } else if let Some(err) = &h.error {
            now = now.push(banner(err));
        } else if h.status == RunState::Complete {
            now = now.push(muted(
                "All selected files matched the built-in SHA-256 and exact length.",
            ));
        }
        let bar_fraction = queue_done as f32 / queue_total.max(1) as f32;
        now = now
            .push(
                row![
                    tag(
                        format!("QUEUE    {queue_done} / {queue_total} processed"),
                        SOFT
                    ),
                    space().width(Fill),
                    muted(h.job.root.to_string_lossy().to_string()).size(12)
                ]
                .align_y(iced::Alignment::Center),
            )
            .push(bar(bar_fraction));
        let summary = if h.job.mode == Mode::Verify {
            h.outcome.verify_text()
        } else {
            h.outcome.download_text()
        };
        if !h.status.busy() {
            now = now.push(muted(summary));
        }
        if matches!(
            h.status,
            RunState::Incomplete | RunState::Paused | RunState::Cancelled
        ) && h.job.mode != Mode::Verify
        {
            now = now.push(
                row![
                    tag("MIRROR FOR NEXT ATTEMPT", SOFT),
                    action(
                        Mirror::Lichess.label(),
                        Some(Message::Mirror(Mirror::Lichess)),
                        false,
                        self.mirror == Mirror::Lichess
                    ),
                    action(
                        Mirror::Sesse.label(),
                        Some(Message::Mirror(Mirror::Sesse)),
                        false,
                        self.mirror == Mirror::Sesse
                    ),
                ]
                .spacing(6)
                .align_y(iced::Alignment::Center),
            );
        }
        let mut controls = row![].spacing(8);
        match h.status {
            RunState::Running => {
                controls = controls
                    .push(action("Pause", Some(Message::Pause), false, false))
                    .push(action("Cancel", Some(Message::Cancel), false, false));
            }
            RunState::Paused => {
                controls = controls
                    .push(action("Resume", Some(Message::Resume), true, false))
                    .push(action("Cancel", Some(Message::Cancel), false, false));
            }
            RunState::Incomplete | RunState::Cancelled => {
                controls =
                    controls.push(action("Retry remaining", Some(Message::Retry), true, false));
            }
            _ => {}
        }
        let log_text = self.log.iter().cloned().collect::<Vec<_>>().join("\n");
        let mut logs = column![
            row![
                title("Session log", 19),
                space().width(Fill),
                action(
                    "Copy log",
                    (!self.log.is_empty()).then_some(Message::Copy(log_text)),
                    false,
                    false
                )
            ]
            .align_y(iced::Alignment::Center)
        ]
        .spacing(7);
        for (i, line) in self.log.iter().rev().take(50).enumerate() {
            logs = logs.push(
                container(text(line).size(13).font(Font::MONOSPACE).color(SOFT))
                    .padding([5, 8])
                    .width(Fill)
                    .style(move |_| {
                        container::Style::default().background(if i % 2 == 0 { NAV } else { CARD })
                    }),
            );
        }
        if self.log.len() > 50 {
            logs = logs.push(muted(
                "Showing the newest 50 entries; copy to get up to 500.",
            ));
        }
        scrollable(
            column![
                layout,
                container(now.push(controls))
                    .width(Fill)
                    .padding(13)
                    .style(card),
                container(logs).padding(13).width(Fill).style(card),
            ]
            .spacing(10),
        )
        .height(Fill)
        .into()
    }

    fn settings(&self) -> Element<'_, Message> {
        let heading = self.hero("03  /  SETTINGS", "Settings & support",
            "Native desktop and command line. No installer, background service, or automatic updates.");
        let set_appearance = container(column![
            title("Appearance & downloads", 21),
            muted("Interface scale"),
            row([("90%", 0.9), ("100%", 1.0), ("115%", 1.15), ("130%", 1.30)].into_iter().map(|(name, n)|
                action(name, Some(Message::Scale(n)), false, (self.scale - n).abs() < 0.01).into())).spacing(6),
            checkbox(self.awake).label("Keep this device awake while downloading")
                .on_toggle_maybe((!self.busy()).then_some(Message::Awake)),
            muted("Windows, macOS and Termux only. The sleep lock is released on pause, stop or completion."),
        ].spacing(8)).width(Fill).padding(15).style(card);
        let update = container(
            column![
                title("Release notifications", 21),
                checkbox(self.updates_enabled)
                    .label("Check for published stable versions")
                    .on_toggle(Message::UpdatesEnabled),
                muted(if self.update_message.is_empty() {
                    "Notification only. The app never replaces itself."
                } else {
                    &self.update_message
                }),
                row![
                    action(
                        "Check now",
                        (self.updates_enabled && !self.update_busy).then_some(Message::CheckUpdate),
                        false,
                        false
                    ),
                    action(
                        "Open GitHub releases",
                        Some(Message::OpenReleases),
                        true,
                        false
                    )
                ]
                .spacing(7),
            ]
            .spacing(9),
        )
        .width(Fill)
        .padding(15)
        .style(card);
        let mut support = column![
            title("Credits & support", 21),
            muted(
                "By JJ_JAGUAR. Standard tablebases by Ronald de Man, hosted by Lichess and Sesse."
            ),
            muted("Smoothed ETA contribution: piano-miles (PR #1)."),
        ]
        .spacing(9);
        for (tag_text, addr) in [
            ("BTC · Bitcoin", "12hpLsgfXGPoFjVf1oWsbjUMPiVaSavdTi"),
            ("ETH · ERC20", "0x11ddf9da829559a2451237fc640d245883ea2793"),
            ("USDT · TRC20", "TB37wTAiKme7CygZsgebhqo4P8xuwkPgpC"),
        ] {
            support = support.push(
                row![
                    tag(tag_text, SOFT).width(96),
                    text(addr).font(Font::MONOSPACE).size(13).width(Fill),
                    action("Copy", Some(Message::Copy(addr.into())), false, false),
                ]
                .align_y(iced::Alignment::Center)
                .spacing(8),
            );
        }
        scrollable(
            column![
                heading,
                set_appearance,
                update,
                container(support).width(Fill).padding(15).style(card)
            ]
            .spacing(10),
        )
        .height(Fill)
        .into()
    }

    pub fn view(&self) -> Element<'_, Message> {
        let pane = match self.page {
            Page::Library => self.library(),
            Page::Transfers => self.transfers(),
            Page::Settings => self.settings(),
        };
        let app = row![
            self.sidebar(),
            container(pane)
                .width(Fill)
                .height(Fill)
                .padding([14, 17])
                .style(flat)
        ];
        if let Some(c) = &self.confirm {
            let mut modal = column![
                tag("CHECK BEFORE CONTINUING", AMBER),
                title(
                    if c.bulk {
                        "Confirm a large selection"
                    } else {
                        "Not enough free space"
                    },
                    27
                ),
                muted(format!(
                    "{} tables · {}",
                    c.job.tables.len(),
                    exact_bytes(c.job.total_bytes())
                )),
                muted(c.job.root.to_string_lossy().to_string()),
            ]
            .spacing(11);
            if let Some((needed, free)) = c.space {
                modal = modal
                    .push(banner(format!(
                        "Need approximately {}; drive has {} free.",
                        bytes(needed),
                        bytes(free)
                    )))
                    .push(
                        checkbox(c.override_space)
                            .label("Continue despite low free space")
                            .on_toggle(Message::OverrideSpace),
                    );
            }
            if c.bulk {
                modal = modal
                    .push(muted(
                        "To confirm 1 TiB or more of table data, type DOWNLOAD.",
                    ))
                    .push(input("DOWNLOAD", &c.text, Some(Message::ConfirmText)));
            }
            modal = modal.push(
                row![
                    action("Go back", Some(Message::ConfirmBack), false, false),
                    action(
                        "Confirm and start",
                        c.valid().then_some(Message::ConfirmStart),
                        true,
                        false
                    )
                ]
                .spacing(8),
            );
            return stack![
                app,
                opaque(
                    container(container(modal).width(520).padding(22).style(card))
                        .center(Fill)
                        .style(|_| container::Style::default().background(BG.scale_alpha(0.85)))
                )
            ]
            .into();
        }
        if self.closing_prompt.is_some() {
            let modal = column![
                title("Stop and close?", 26),
                muted("The current job will safely finish its write. Partial downloads remain resumable."),
                row![action("Keep working", Some(Message::CloseStay), false, false),
                    action("Stop and close", Some(Message::CloseConfirm), true, false)].spacing(8)
            ].spacing(12);
            return stack![
                app,
                opaque(
                    container(container(modal).width(475).padding(22).style(card))
                        .center(Fill)
                        .style(|_| container::Style::default().background(BG.scale_alpha(0.85)))
                )
            ]
            .into();
        }
        app.into()
    }
}
