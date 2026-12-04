// LLM generated debug console

mod app;
mod commands;
mod logs;
mod ui;

use crossterm::event::EventStream;
use futures::StreamExt as _;
use n0_error::{Result, anyerr};
use ractor::{Actor, ActorRef, call};
use shoppinglist_core::{
    actor::Instrumented,
    mesh::{
        application_state::{ApplicationStateActor, ApplicationStateArgs},
        local_state::{LocalStateActor, LocalStateArgs},
        synced_state::{SyncedStateActor, SyncedStateArgs, SyncedStateMsg},
    },
};
use tokio::sync::{broadcast::error::RecvError, mpsc};

use crate::app::{App, AppEvent};

/// Where the console keeps its state, relative to the current directory.
const STATE_DIR: &str = ".debug-console-state";

#[tokio::main]
async fn main() -> Result<()> {
    let persist = match std::env::args().nth(1).as_deref() {
        None => true,
        Some("--no-persist") => false,
        Some(arg) => {
            eprintln!("unknown argument {arg:?}\nusage: debug-console [--no-persist]");
            std::process::exit(2);
        }
    };
    let (config_dir, data_dir) = if persist {
        let root = std::env::current_dir()
            .map_err(|err| anyerr!("Could not find the current directory: {err}"))?
            .join(STATE_DIR);
        let config_dir = root.join("config");
        std::fs::create_dir_all(&config_dir)
            .map_err(|err| anyerr!("Could not create {config_dir:?}: {err}"))?;
        println!("keeping state in {root:?} (--no-persist to keep it in memory)");
        (Some(config_dir), Some(root.join("data")))
    } else {
        println!("keeping state in memory");
        (None, None)
    };

    let (filter, mut log_lines) = logs::init();

    println!("starting…");
    let (local_state, _) = Actor::spawn(
        None,
        Instrumented(LocalStateActor),
        LocalStateArgs::load(config_dir)?,
    )
    .await
    .map_err(|err| anyerr!("Could not start local state: {err}"))?;
    let (app_state, _) = Actor::spawn(
        None,
        Instrumented(ApplicationStateActor),
        ApplicationStateArgs { is_active: true },
    )
    .await
    .map_err(|err| anyerr!("Could not start application state: {err}"))?;
    let (synced_state, _) = Actor::spawn(
        None,
        Instrumented(SyncedStateActor),
        SyncedStateArgs {
            local_db: local_state.clone(),
            app_state,
            data_dir,
        },
    )
    .await
    .map_err(|err| anyerr!("Could not start synced state: {err}"))?;

    let (tx, mut events) = mpsc::unbounded_channel();
    follow_changes(&synced_state, tx.clone()).await?;

    let mut app = App::new(synced_state.clone(), tx, filter);
    let mut terminal = ratatui::init();
    let mut input = EventStream::new();
    let result = loop {
        if let Err(err) = terminal.draw(|frame| ui::draw(frame, &mut app)) {
            break Err(anyerr!("Could not draw: {err}"));
        }
        tokio::select! {
            event = input.next() => match event {
                Some(Ok(event)) => app.handle_terminal(event),
                Some(Err(err)) => break Err(anyerr!("Could not read input: {err}")),
                None => break Ok(()),
            },
            Some(line) = log_lines.recv() => {
                app.log_line(line);
                // Take everything that's queued so a burst is one redraw.
                while let Ok(line) = log_lines.try_recv() {
                    app.log_line(line);
                }
            }
            Some(event) = events.recv() => app.handle(event),
        }
        for text in app.to_copy.drain(..) {
            let _ = crossterm::execute!(
                std::io::stdout(),
                crossterm::clipboard::CopyToClipboard::to_clipboard_from(text)
            );
        }
        if app.quit {
            break Ok(());
        }
    };
    ratatui::restore();
    for link in &app.share_links {
        println!("shared: {link}");
    }

    println!("stopping…");
    stop(&synced_state).await;
    stop(&local_state).await;
    result
}

/// Forwards the synced state's change notifications (which include changes to
/// every shopping list) to the app.
async fn follow_changes(
    synced_state: &ActorRef<SyncedStateMsg>,
    tx: mpsc::UnboundedSender<AppEvent>,
) -> Result<()> {
    let mut changes = call!(synced_state, SyncedStateMsg::SubscribeChanges)
        .map_err(|err| anyerr!("Could not subscribe to changes: {err}"))?;
    tokio::spawn(async move {
        while let Ok(_) | Err(RecvError::Lagged(_)) = changes.recv().await {
            if tx.send(AppEvent::Changed).is_err() {
                break;
            }
        }
    });
    Ok(())
}

async fn stop<M: ractor::Message>(actor: &ActorRef<M>) {
    if let Err(err) = actor.get_cell().stop_and_wait(None, None).await {
        eprintln!("An actor did not stop cleanly: {err:?}");
    }
}
