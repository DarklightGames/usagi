//! `usagi-tui`: a terminal UI for browsing an Unreal Engine 2 game's
//! packages and classes, read through `usagi-runtime`.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use crossterm::event::{self, Event, KeyEventKind};
use usagi_runtime::Game;
use usagi_tui::graphics::{self, Graphics};
use usagi_tui::{App, Data};

/// Browse an Unreal Engine 2 game's packages and classes.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// The game's folder, a mod's, or any folder inside one (the nearest
    /// with a `System/Default.ini`). Defaults to the current folder.
    path: Option<PathBuf>,
    /// How to draw textures: the terminal's graphics protocol if it's
    /// recognised, or the one given.
    #[arg(long, value_enum, default_value_t = Graphics::Auto)]
    graphics: Graphics,
}

fn main() -> ExitCode {
    let args = Args::parse();
    let path = args.path.unwrap_or_else(|| PathBuf::from("."));
    let Some(game) = Game::find(&path) else {
        eprintln!(
            "usagi-tui: {} isn't in a game: no folder above it has a System/Default.ini",
            path.display()
        );
        return ExitCode::FAILURE;
    };
    let data = Data::new(game);
    let mut terminal = ratatui::init();
    let mut app = App::new(data, graphics::picker(args.graphics));
    let result = run(&mut terminal, &mut app, args.graphics);
    ratatui::restore();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("usagi-tui: {}", e);
            ExitCode::FAILURE
        }
    }
}

fn run(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    choice: Graphics,
) -> std::io::Result<()> {
    let mut shown = None;
    while !app.quit {
        // A terminal keeps an image until it's told to remove it, or the
        // cells under it are written again; ratatui writes only the cells
        // that change. So when the image changes or goes away, the old one is
        // deleted (Kitty's) and the screen cleared and drawn again whole
        // (Sixel's and iTerm2's), and the new one is sent again after that.
        let image = app.image();
        if image != shown {
            if shown.is_some() {
                graphics::delete_images(&mut std::io::stdout())?;
                terminal.clear()?;
                app.forget_images();
            }
            shown = image;
        }
        terminal.draw(|frame| app.draw(frame))?;
        match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => app.key(key),
            // Changing the font size resizes the terminal, and changes the
            // size of a cell in pixels, which images are scaled by.
            Event::Resize(..) => app.set_picker(graphics::picker(choice)),
            _ => {}
        }
    }
    // Leave no image in the terminal behind.
    if shown.is_some() {
        graphics::delete_images(&mut std::io::stdout())?;
    }
    Ok(())
}
