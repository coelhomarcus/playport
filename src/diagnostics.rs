use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};

static LOG: OnceLock<Log> = OnceLock::new();
static DROPPED: AtomicU64 = AtomicU64::new(0);

struct Log {
    path: PathBuf,
    started: Instant,
    sender: SyncSender<Message>,
}

enum Message {
    Entry(String),
    Finish,
}

pub struct Session(Option<JoinHandle<()>>);

impl Session {
    pub fn start() -> Result<Self> {
        let unix_ms = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
        let pid = std::process::id();
        let filename = format!("playport-{unix_ms}-{pid}.log");
        let (path, mut file, fallback) = open(&filename)?;
        writeln!(
            file,
            "PlayPort {} diagnostics | os={} arch={} pid={pid} started_unix_ms={unix_ms}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
        )?;
        if let Some(reason) = fallback {
            writeln!(
                file,
                "Using the user data directory for diagnostics: {reason:#}"
            )?;
        }
        let (sender, receiver) = mpsc::sync_channel(256);
        let worker = thread::Builder::new()
            .name("diagnostics writer".into())
            .spawn(move || {
                while let Ok(Message::Entry(entry)) = receiver.recv() {
                    if let Err(error) = file.write_all(entry.as_bytes()) {
                        eprintln!("Could not write PlayPort diagnostics: {error}");
                        return;
                    }
                }
                let _ = writeln!(
                    file,
                    "Diagnostics closed | dropped_entries={}",
                    DROPPED.load(Relaxed)
                );
            })?;
        LOG.set(Log {
            path,
            started: Instant::now(),
            sender,
        })
        .map_err(|_| anyhow::anyhow!("diagnostics already started"))?;
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            event("panic", format_args!("{info}"));
            previous(info);
        }));
        Ok(Self(Some(worker)))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(log) = LOG.get() {
            let _ = log.sender.send(Message::Finish);
        }
        if let Some(worker) = self.0.take() {
            let _ = worker.join();
        }
    }
}

fn open(filename: &str) -> Result<(PathBuf, File, Option<anyhow::Error>)> {
    let beside_executable = || {
        let executable = std::env::current_exe()?;
        let directory = executable
            .parent()
            .context("executable has no parent directory")?;
        create(directory, filename)
    };
    match beside_executable() {
        Ok((path, file)) => Ok((path, file, None)),
        Err(error) => {
            let (path, file) = (|| {
                let profile = crate::setup::Profile::path()?;
                let directory = profile.parent().context("profile has no parent directory")?;
                fs::create_dir_all(directory)?;
                create(directory, filename)
            })().with_context(|| format!("could not create the log beside the executable ({error:#}) or in the user data directory"))?;
            Ok((path, file, Some(error)))
        }
    }
}

fn create(directory: &Path, filename: &str) -> Result<(PathBuf, File)> {
    let path = directory.join(filename);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| format!("open log {}", path.display()))?;
    Ok((path, file))
}

pub fn path() -> Option<&'static Path> {
    LOG.get().map(|log| log.path.as_path())
}

pub fn enabled() -> bool {
    LOG.get().is_some()
}

pub fn event(scope: &str, args: fmt::Arguments<'_>) {
    let Some(log) = LOG.get() else { return };
    let entry = format!(
        "{:>10.3}s [{scope}] {args}\n",
        log.started.elapsed().as_secs_f64()
    );
    if matches!(
        log.sender.try_send(Message::Entry(entry)),
        Err(TrySendError::Full(_))
    ) {
        DROPPED.fetch_add(1, Relaxed);
    }
}
