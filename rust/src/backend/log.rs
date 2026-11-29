//! The launcher's one diagnostics channel, built so the release can stay a single file that
//! leaves nothing behind in normal use (see `docs/adr/0014-on-demand-diagnostics-log.md`):
//!
//! - Every line is kept in a capped in-memory buffer, and nothing touches the disk. The
//!   Launcher page's "Save log…" / "Copy log" buttons export it (`report()`) for a bug report.
//! - `--log` additionally streams every line to `launcher.log` next to the exe as it happens,
//!   for problems the in-memory buffer can't outlive (`--no-ui`, the game failing to start).
//! - A panic writes `launcher-crash.log` next to the exe, and only then.
//!
//! Lines also still go to stderr, visible when the launcher is started from a terminal. Kept
//! to this one module so nothing else in the codebase prints directly (`clippy::print_stderr`
//! enforces that).

use std::collections::VecDeque;
use std::fmt::{Arguments, Write as _};
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many lines the in-memory buffer keeps; older ones are dropped first. A few thousand
/// lines is a few hundred KB at most, and far more than one session produces.
const MAX_LINES: usize = 2000;

/// Written next to the exe only when the launcher is started with `--log`.
pub const LOG_FILE: &str = "launcher.log";
/// Written next to the exe only when the launcher panics.
pub const CRASH_FILE: &str = "launcher-crash.log";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Level::Info => "INFO ",
            Level::Warn => "WARN ",
            Level::Error => "ERROR",
        }
    }
}

struct State {
    lines: VecDeque<String>,
    dropped: usize,
    /// Facts shown at the top of every report (campaign, game folder, ...). Replaced in place
    /// by key, so they stay current and are never lost to the buffer's cap.
    facts: Vec<(String, String)>,
    file: Option<File>,
    started: Option<SystemTime>,
}

static STATE: Mutex<State> =
    Mutex::new(State { lines: VecDeque::new(), dropped: 0, facts: Vec::new(), file: None, started: None });

/// A panic elsewhere must never stop the log from working (least of all in the panic hook),
/// so a poisoned lock is simply taken over.
fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Routine progress worth having in a bug report ("downloading X", "starting the game").
pub fn info(message: Arguments) {
    record(Level::Info, message);
}

/// Report a non-fatal problem, e.g. `log::warning(format_args!("couldn't read {rel}: {e}"))`.
pub fn warning(message: Arguments) {
    record(Level::Warn, message);
}

/// Something the player saw fail (an install, a download, a save).
pub fn error(message: Arguments) {
    record(Level::Error, message);
}

fn record(level: Level, message: Arguments) {
    let line = format!("{} {} {message}", clock(SystemTime::now()), level.tag());
    #[expect(clippy::print_stderr, reason = "this function is the launcher's sanctioned stderr channel")]
    {
        eprintln!("{line}");
    }
    push_line(&mut state(), line);
}

fn push_line(st: &mut State, line: String) {
    if let Some(file) = st.file.as_mut() {
        // Unbuffered on purpose: the process may exec() into the game or crash right after.
        let _ = writeln!(file, "{line}");
    }
    st.lines.push_back(line);
    while st.lines.len() > MAX_LINES {
        st.lines.pop_front();
        st.dropped += 1;
    }
}

/// Set (or replace) a fact shown in the report header, e.g. `set_fact("campaign", "ce")`.
pub fn set_fact(key: &str, value: impl Into<String>) {
    let value = value.into();
    let mut st = state();
    match st.facts.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = value,
        None => st.facts.push((key.to_string(), value)),
    }
}

/// Call once at startup: records the start time and the facts every report needs.
pub fn start_session(args: &[String], launcher_dir: &Path) {
    state().started = Some(SystemTime::now());
    set_fact("launcher version", env!("CARGO_PKG_VERSION"));
    set_fact("os", format!("{} {}", std::env::consts::OS, std::env::consts::ARCH));
    set_fact("launcher folder", launcher_dir.display().to_string());
    set_fact("arguments", if args.len() > 1 { args[1..].join(" ") } else { "(none)".to_string() });
}

/// `--log`: from now on, also write every line to `launcher.log` in `dir` (replacing the
/// previous run's file), starting with the header and whatever was logged before this call.
pub fn enable_file(dir: &Path) -> Result<PathBuf, String> {
    let path = dir.join(LOG_FILE);
    let mut file = File::create(&path).map_err(|e| format!("couldn't create {}: {e}", path.display()))?;
    let mut st = state();
    let _ = file.write_all(render(&st).as_bytes());
    st.file = Some(file);
    Ok(path)
}

/// The full log as text: a header with the facts, then every buffered line.
pub fn report() -> String {
    render(&state())
}

fn render(st: &State) -> String {
    let mut out = String::from("Fallout 2 Launcher diagnostics log\n");
    if let Some(started) = st.started {
        let _ = writeln!(out, "session started: {} UTC", timestamp(started));
    }
    let _ = writeln!(out, "report made:     {} UTC", timestamp(SystemTime::now()));
    for (key, value) in &st.facts {
        let _ = writeln!(out, "{key}: {value}");
    }
    out.push_str("----------------------------------------\n");
    if st.dropped > 0 {
        let _ = writeln!(out, "({} older lines dropped)", st.dropped);
    }
    for line in &st.lines {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Default file name for "Save log…", e.g. `f2launcher-log-20261129-143005.txt`.
pub fn suggested_file_name() -> String {
    let u = Utc::from(SystemTime::now());
    format!("f2launcher-log-{:04}{:02}{:02}-{:02}{:02}{:02}.txt", u.year, u.month, u.day, u.hour, u.minute, u.second)
}

/// Write `launcher-crash.log` into `dir` whenever the launcher panics, then let the default
/// hook print the panic as usual. Nothing is written unless a panic actually happens.
pub fn install_panic_hook(dir: PathBuf) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let line = format!(
            "{} {} launcher crashed: {info}\nbacktrace:\n{backtrace}",
            clock(SystemTime::now()),
            Level::Error.tag()
        );
        // `try_lock`, not `lock`: if the panic happened while this thread held the log lock,
        // waiting on it would hang the crash forever. Fall back to just the crash itself.
        let text = match STATE.try_lock() {
            Ok(mut st) => {
                push_line(&mut st, line);
                render(&st)
            }
            Err(std::sync::TryLockError::Poisoned(p)) => {
                let mut st = p.into_inner();
                push_line(&mut st, line);
                render(&st)
            }
            Err(std::sync::TryLockError::WouldBlock) => format!("Fallout 2 Launcher crash\n{line}\n"),
        };
        let _ = std::fs::write(dir.join(CRASH_FILE), text);
        default_hook(info);
    }));
}

/// Write `launcher-crash.log` into `dir` now, for a fatal error that isn't a panic (e.g. the
/// window couldn't be created).
pub fn write_crash_file(dir: &Path) {
    let _ = std::fs::write(dir.join(CRASH_FILE), report());
}

/// `HH:MM:SS.mmm` (UTC) for each line; the date is in the header.
fn clock(t: SystemTime) -> String {
    let u = Utc::from(t);
    let millis = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_millis());
    format!("{:02}:{:02}:{:02}.{millis:03}", u.hour, u.minute, u.second)
}

/// `YYYY-MM-DD HH:MM:SS` (UTC).
fn timestamp(t: SystemTime) -> String {
    let u = Utc::from(t);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", u.year, u.month, u.day, u.hour, u.minute, u.second)
}

/// UTC calendar fields, so the launcher doesn't need a date/time dependency just to stamp
/// log lines.
#[derive(Debug, PartialEq, Eq)]
struct Utc {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

impl From<SystemTime> for Utc {
    /// Howard Hinnant's days-to-civil algorithm (proleptic Gregorian calendar).
    fn from(t: SystemTime) -> Self {
        let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let secs = i64::try_from(secs).unwrap_or(i64::MAX);
        let days = secs.div_euclid(86_400);
        let in_day = secs.rem_euclid(86_400);

        let shifted = days + 719_468;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted.rem_euclid(146_097);
        let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_index = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_index + 2) / 5 + 1;
        let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };

        let small = |v: i64| u32::try_from(v).unwrap_or(0);
        Utc {
            year: year_of_era + era * 400 + i64::from(month <= 2),
            month: small(month),
            day: small(day),
            hour: small(in_day / 3600),
            minute: small(in_day % 3600 / 60),
            second: small(in_day % 60),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn empty_state() -> State {
        State { lines: VecDeque::new(), dropped: 0, facts: Vec::new(), file: None, started: None }
    }

    #[test]
    fn utc_matches_known_dates() {
        let utc = |year, month, day, hour, minute, second| Utc { year, month, day, hour, minute, second };
        assert_eq!(Utc::from(at(0)), utc(1970, 1, 1, 0, 0, 0));
        // A leap day in a century leap year.
        assert_eq!(Utc::from(at(951_827_696)), utc(2000, 2, 29, 12, 34, 56));
        assert_eq!(Utc::from(at(1_795_996_799)), utc(2026, 11, 29, 23, 59, 59));
    }

    #[test]
    fn timestamp_and_clock_are_zero_padded() {
        assert_eq!(timestamp(at(951_827_696)), "2000-02-29 12:34:56");
        assert_eq!(clock(at(3661) + Duration::from_millis(7)), "01:01:01.007");
    }

    #[test]
    fn buffer_is_capped_and_counts_what_it_dropped() {
        let mut st = empty_state();
        for i in 0..MAX_LINES + 5 {
            push_line(&mut st, format!("line {i}"));
        }
        assert_eq!(st.lines.len(), MAX_LINES);
        assert_eq!(st.dropped, 5);
        assert_eq!(st.lines.front().map(String::as_str), Some("line 5"));
        assert!(render(&st).contains("(5 older lines dropped)"));
    }

    #[test]
    fn render_puts_facts_before_lines() {
        let mut st = empty_state();
        st.facts.push(("campaign".to_string(), "ce".to_string()));
        push_line(&mut st, "hello".to_string());
        let text = render(&st);
        let fact = text.find("campaign: ce").unwrap();
        let line = text.find("hello").unwrap();
        assert!(fact < line);
    }

    #[test]
    fn file_mode_writes_lines_as_they_happen() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(LOG_FILE);
        let mut st = empty_state();
        st.file = Some(File::create(&path).unwrap());
        push_line(&mut st, "streamed".to_string());
        assert!(std::fs::read_to_string(&path).unwrap().contains("streamed"));
    }

    #[test]
    fn suggested_file_name_has_the_expected_shape() {
        let name = suggested_file_name();
        assert!(name.starts_with("f2launcher-log-"));
        assert_eq!(Path::new(&name).extension().and_then(|e| e.to_str()), Some("txt"));
        assert_eq!(name.len(), "f2launcher-log-20261129-143005.txt".len());
    }
}
