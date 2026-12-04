//! A small log next to the dock's data. The installed dock has no console,
//! so what it writes to stderr is lost; this keeps the rare events that
//! explain a problem afterwards (errors, the dock hiding for a full-screen
//! app, starting). Nothing is written while the dock is idle.

use std::{
    env,
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::{
        OnceLock,
        mpsc::{self, SyncSender},
    },
    thread,
    time::Duration,
};

use windows::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

/// Past this size the log becomes `muelle.old.log` and starts again, so
/// it never holds more than twice this.
const LIMIT: u64 = 256 * 1024;
const LINE_LIMIT: usize = 4096;
static WRITER: OnceLock<Option<SyncSender<Message>>> = OnceLock::new();

enum Message {
    Line(SYSTEMTIME, String),
    Record(SYSTEMTIME, Table, String),
    Flush(mpsc::Sender<()>),
}

/// A CSV file next to the log: its name and header row.
#[derive(Clone, Copy)]
struct Table {
    file: &'static str,
    header: &'static str,
}

/// Larger than the log's: a row a minute fills it in about four days.
const TABLE_LIMIT: u64 = 1024 * 1024;

/// Queues diagnostic output. A slow disk or a full queue never holds the UI.
pub fn line(text: &str) {
    if let Some(writer) = writer() {
        let end = text.floor_char_boundary(text.len().min(LINE_LIMIT));
        // SAFETY: Read-only clock query; timestamps reflect the event time.
        let now = unsafe { GetLocalTime() };
        let _ = writer.try_send(Message::Line(now, text[..end].to_owned()));
    }
}

/// The writer thread's queue, started the first time.
fn writer() -> Option<&'static SyncSender<Message>> {
    WRITER
        .get_or_init(|| {
            let (sender, receiver) = mpsc::sync_channel(64);
            thread::Builder::new()
                .name("muelle-log".into())
                .spawn(move || {
                    let folder =
                        env::var_os("LOCALAPPDATA").map(|folder| Path::new(&folder).join("Muelle"));
                    let path = folder.as_ref().map(|folder| folder.join("muelle.log"));
                    for message in receiver {
                        match message {
                            Message::Line(now, text) => {
                                eprintln!("muelle: {text}");
                                if let Some(path) = &path {
                                    let _ = write_record(path, now, &text);
                                }
                            }
                            Message::Record(now, table, row) => {
                                if let Some(folder) = &folder {
                                    let _ = write_row(
                                        &folder.join(table.file),
                                        table.header,
                                        now,
                                        &row,
                                    );
                                }
                            }
                            Message::Flush(done) => {
                                let _ = done.send(());
                            }
                        }
                    }
                })
                .ok()
                .map(|_| sender)
        })
        .as_ref()
}

/// Queues `row` for the CSV file `file` (next to the log; `header` starts a
/// new file), after a column with the local time. Like [`line`], it never
/// waits for the disk.
pub fn record(file: &'static str, header: &'static str, row: String) {
    if let Some(writer) = writer() {
        // SAFETY: Read-only clock query.
        let now = unsafe { GetLocalTime() };
        let _ = writer.try_send(Message::Record(now, Table { file, header }, row));
    }
}

fn write_row(path: &Path, header: &str, now: SYSTEMTIME, row: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let size = fs::metadata(path).map_or(0, |meta| meta.len());
    if size + row.len() as u64 + 32 > TABLE_LIMIT {
        let old = path.with_extension("old.csv");
        let _ = fs::remove_file(&old);
        fs::rename(path, old)?;
    }
    let new = !path.exists();
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if new {
        writeln!(file, "{header}")?;
    }
    writeln!(
        file,
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02},{row}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    )
}

/// Best-effort drain at process exit, with a fixed upper bound.
pub fn flush() {
    if let Some(Some(writer)) = WRITER.get() {
        let (done, wait) = mpsc::channel();
        if writer.try_send(Message::Flush(done)).is_ok() {
            let _ = wait.recv_timeout(Duration::from_millis(150));
        }
    }
}

fn write_record(path: &Path, now: SYSTEMTIME, text: &str) -> std::io::Result<()> {
    let record = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {text}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond, now.wMilliseconds
    );
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    if fs::metadata(path).is_ok_and(|meta| meta.len() + record.len() as u64 + 1 > LIMIT) {
        let old = path.with_extension("old.log");
        match fs::remove_file(&old) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        fs::rename(path, old)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{record}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_starts_with_its_header_and_stays_bounded() -> std::io::Result<()> {
        let folder = env::temp_dir().join(format!("muelle-table-test-{}", std::process::id()));
        let path = folder.join("tabla.csv");
        let _ = fs::remove_file(&path);
        write_row(&path, "fecha,a", SYSTEMTIME::default(), "1")?;
        write_row(&path, "fecha,a", SYSTEMTIME::default(), "2")?;
        assert_eq!(
            fs::read_to_string(&path)?,
            "fecha,a\n0000-00-00 00:00:00,1\n0000-00-00 00:00:00,2\n"
        );
        let row = "x".repeat(4096);
        for _ in 0..600 {
            write_row(&path, "fecha,a", SYSTEMTIME::default(), &row)?;
        }
        assert!(fs::metadata(&path)?.len() <= TABLE_LIMIT);
        assert!(fs::read_to_string(&path)?.starts_with("fecha,a\n"));
        fs::remove_dir_all(folder)
    }

    #[test]
    fn rotation_replaces_the_previous_backup_and_bounds_both_files() -> std::io::Result<()> {
        let folder = env::temp_dir().join(format!("muelle-log-test-{}", std::process::id()));
        let path = folder.join("muelle.log");
        let message = "a".repeat(LINE_LIMIT);
        for _ in 0..200 {
            write_record(&path, SYSTEMTIME::default(), &message)?;
        }
        assert!(fs::metadata(&path)?.len() <= LIMIT);
        let old = path.with_extension("old.log");
        assert!(fs::metadata(&old)?.len() <= LIMIT);
        fs::remove_file(path)?;
        fs::remove_file(old)?;
        fs::remove_dir(folder)
    }
}
