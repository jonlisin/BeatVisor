// Single-instance arbitration that survives mixed integrity levels.
//
// The named-mutex arbitration used before could not do this job on Windows: a
// mutex created by an elevated process carries that token's DACL, so a standard
// instance fails to open it, assumes it is the first owner and starts a second
// copy — repeating "Run as administrator" from the shell piled up several
// processes. The mirror case was just as bad: with a standard instance running,
// an elevated launch *could* open the mutex, so it forwarded into the standard
// instance and exited, which is why the app still reported standard rights after
// an administrator launch.
//
// A lock on a file inside the user's own app data is integrity-independent, is
// released by the OS the moment the process dies, and keeps the arbitration free
// of Win32 calls. Coordination between the two instances goes through a request
// file the running instance watches: `focus` brings its window to the front,
// `quit` makes it step aside so an elevated launch can take over.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const LOCK_FILE: &str = "instance.lock";
const STATE_FILE: &str = "instance.json";
const REQUEST_FILE: &str = "instance-request.json";

/// How long a takeover from an elevated launch waits for the standard instance.
const TAKEOVER_TIMEOUT: Duration = Duration::from_secs(4);

pub enum Instance {
    /// This process owns the app. The handle must stay alive for the whole run.
    Primary(Option<File>),
    /// Another instance already runs with the same or higher rights; it was asked
    /// to come to the front and this launch is done.
    Duplicate,
    /// A running instance could not be replaced; carry the message to the log.
    Blocked(String),
}

/// Keeps the lock file open (and therefore locked) for the process lifetime.
static LOCK_HANDLE: OnceLock<File> = OnceLock::new();

/// App data directory, matching the one `store` writes the settings into.
///
/// Resolved once: the watchdog asks for it every half second, and the directory
/// never changes during a run.
fn data_dir() -> PathBuf {
    static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
    DIRECTORY
        .get_or_init(|| {
            let base = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
                .unwrap_or_else(std::env::temp_dir);
            let directory = base.join("BeatVisor");
            let _ = fs::create_dir_all(&directory);
            directory
        })
        .clone()
}

fn lock_path() -> PathBuf {
    data_dir().join(LOCK_FILE)
}

/// Try to take the exclusive lock. `Ok(None)` means another instance holds it.
fn try_lock(path: &PathBuf) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}

/// Record which process owns the app and drop any stale request.
fn publish(file: File, elevated: bool) -> Instance {
    let directory = data_dir();
    let state = format!(
        "{{\"pid\":{},\"elevated\":{}}}",
        std::process::id(),
        elevated
    );
    let _ = fs::write(directory.join(STATE_FILE), state);
    let _ = fs::remove_file(directory.join(REQUEST_FILE));
    Instance::Primary(Some(file))
}

/// Whether the instance holding the lock runs elevated, if it has said so yet.
fn holder_elevated() -> Option<bool> {
    let text = fs::read_to_string(data_dir().join(STATE_FILE)).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("elevated")?.as_bool()
}

fn send_request(action: &str) {
    let _ = fs::write(data_dir().join(REQUEST_FILE), action.as_bytes());
}

fn read_request() -> Option<String> {
    let text = fs::read_to_string(data_dir().join(REQUEST_FILE)).ok()?;
    let action = text.trim();
    (!action.is_empty()).then(|| action.to_string())
}

fn clear_request() {
    let _ = fs::remove_file(data_dir().join(REQUEST_FILE));
}

/// Decide whether this process should own the app.
///
/// `elevated` is the real token elevation, not the relaunch marker: the decision
/// below is about which instance deserves to stay alive. `handoff` marks the
/// relaunch child, which usually finds the parent still tearing down and simply
/// waits for the lock, so the marker mainly shortens the timeout story.
pub fn claim(elevated: bool, handoff: bool) -> Instance {
    let path = lock_path();
    match try_lock(&path) {
        Ok(Some(file)) => return publish(file, elevated),
        Ok(None) => {}
        Err(error) => {
            // An unwritable lock file must not make the app unusable.
            eprintln!("Failed to open the instance lock: {error}");
            return Instance::Primary(None);
        }
    }

    // Another copy is running. Give it a moment to announce its rights: a launch
    // that lands while the previous copy is still starting up has no state file.
    let mut holder: Option<bool> = None;
    let probe_deadline = Instant::now() + Duration::from_millis(900);
    while Instant::now() < probe_deadline {
        holder = holder_elevated();
        if holder.is_some() {
            break;
        }
        if let Ok(Some(file)) = try_lock(&path) {
            return publish(file, elevated);
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    let holder_elevated = holder.unwrap_or(false);

    if elevated && !holder_elevated {
        // An administrator launch outranks a standard instance: ask it to quit and
        // take the lock over. This is what makes "Run as administrator" actually
        // end up as an elevated session instead of a forwarded standard one.
        send_request("quit");
        let deadline = Instant::now() + TAKEOVER_TIMEOUT;
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(120));
            match try_lock(&path) {
                Ok(Some(file)) => return publish(file, elevated),
                Ok(None) => {}
                Err(error) => {
                    eprintln!("Failed to take over the instance lock: {error}");
                    break;
                }
            }
        }
        clear_request();
        return Instance::Blocked(
            "另一个 BeatVisor 实例仍在使用中，请先退出后再以管理员身份启动。".to_string(),
        );
    }

    // Same or higher rights on the running copy: hand the request over and let it
    // own the session. A relaunch child waits a little longer, in case that copy
    // is the parent that is already on its way out.
    send_request("focus");
    let wait = if handoff {
        Duration::from_secs(2)
    } else {
        Duration::from_millis(400)
    };
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        if let Ok(Some(file)) = try_lock(&path) {
            return publish(file, elevated);
        }
    }
    Instance::Duplicate
}

/// Park the lock handle for the process lifetime.
pub fn keep_lock(file: Option<File>) {
    if let Some(file) = file {
        let _ = LOCK_HANDLE.set(file);
    }
}

/// Watch the request file and act on what another launch asked for.
pub fn spawn_watchdog(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(500));
        let Some(action) = read_request() else {
            continue;
        };
        clear_request();
        match action.as_str() {
            "focus" => crate::tray::show_main_window(&app),
            "quit" => {
                // A newer, more privileged launch is taking over.
                app.exit(0);
                return;
            }
            _ => {}
        }
    });
}
