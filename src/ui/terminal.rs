use std::io::{self, stdout};
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::{SynchronizedUpdate, cursor, execute, queue, terminal};
use ratatui::backend::CrosstermBackend;

/// Static views have no timer. A resize requests a fresh frame without
/// synthesizing a key. The live dashboard has its own timed render loop.
pub(crate) fn wait_for_input() -> io::Result<Option<crossterm::event::KeyEvent>> {
    use crossterm::event::{self, Event, KeyEventKind};
    loop {
        match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => return Ok(Some(key)),
            Event::Resize(..) => return Ok(None),
            _ => {}
        }
    }
}

// The dashboard renders on a worker thread, but shares stdout with the menus.
static ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) struct Screen {
    owner: bool,
}

fn restore() {
    if ACTIVE.swap(false, Ordering::SeqCst) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(
            stdout(),
            terminal::EndSynchronizedUpdate,
            cursor::Show,
            terminal::LeaveAlternateScreen
        );
    }
}

impl Screen {
    pub(crate) fn enter() -> io::Result<Self> {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| {
            let original = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                restore();
                original(info);
            }));
        });
        let owner = !ACTIVE.load(Ordering::SeqCst);
        if owner {
            execute!(stdout(), terminal::EnterAlternateScreen)?;
            ACTIVE.store(true, Ordering::SeqCst);
        }
        Ok(Self { owner })
    }

    /// External editors manage the alternate screen themselves.
    pub(crate) fn outside<T>(run: impl FnOnce() -> T) -> T {
        let active = ACTIVE.load(Ordering::SeqCst);
        restore();
        let result = run();
        if active && execute!(stdout(), terminal::EnterAlternateScreen).is_ok() {
            ACTIVE.store(true, Ordering::SeqCst);
        }
        result
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if self.owner {
            restore();
        }
    }
}

/// Raw input belongs to a view, not to the session: line prompts between
/// views still need the terminal's normal input handling.
pub(crate) struct TerminalGuard {
    _screen: Screen,
}

impl TerminalGuard {
    pub(crate) fn enter() -> io::Result<Self> {
        let screen = Screen::enter()?;
        terminal::enable_raw_mode()?;
        Ok(Self { _screen: screen })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

pub(crate) struct View {
    terminal: ratatui::Terminal<CrosstermBackend<io::Stdout>>,
    first: bool,
}

impl View {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            terminal: ratatui::Terminal::new(CrosstermBackend::new(stdout()))?,
            first: true,
        })
    }

    pub(crate) fn draw(&mut self, render: impl FnOnce(&mut ratatui::Frame)) -> io::Result<()> {
        if self.first {
            // A fresh ratatui buffer cannot see the previous view's cells.
            // Erase them and paint the replacement in the same update.
            stdout().sync_update(|out| -> io::Result<()> {
                queue!(out, terminal::Clear(terminal::ClearType::All))?;
                self.terminal.draw(render)?;
                Ok(())
            })??;
            self.first = false;
        } else {
            self.terminal.draw(render)?;
        }
        Ok(())
    }
}
