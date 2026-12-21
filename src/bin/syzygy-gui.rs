#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod desktop;

use clap::Parser;
use iced::window;
use std::path::PathBuf;

#[derive(Debug, Clone, Parser)]
#[command(version, about = "Syzygy Manager native desktop")]
struct Options {
    #[arg(long, value_name = "FOLDER")]
    library: Option<PathBuf>,
    #[arg(long)]
    no_update: bool,
    #[arg(long, hide = true, requires = "library")]
    desktop_smoke: Option<PathBuf>,
}

fn main() -> iced::Result {
    let opts = Options::parse();
    iced::application(
        move || desktop::Desk::boot(opts.clone()),
        desktop::Desk::update,
        desktop::Desk::view,
    )
    .title("Syzygy Manager")
    .window(window::Settings {
        size: iced::Size::new(1170., 810.),
        min_size: Some(iced::Size::new(850., 630.)),
        position: window::Position::Centered,
        exit_on_close_request: false,
        ..window::Settings::default()
    })
    .theme(desktop::Desk::theme)
    .scale_factor(desktop::Desk::scale)
    .subscription(desktop::Desk::subscription)
    .run()
}
