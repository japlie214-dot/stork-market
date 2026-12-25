//! Where request lines go: the Python service in a child process, or a fake.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use parking_lot::Mutex;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::client::Settings;
use crate::error::{Error, ErrorKind, Result};

/// One running service. `receive` closing means it has stopped.
pub struct Connection {
    /// Request lines, without the newline.
    pub send: mpsc::UnboundedSender<String>,
    pub receive: mpsc::UnboundedReceiver<String>,
    /// The last things it said on stderr, for error messages.
    pub log: Arc<Mutex<VecDeque<String>>>,
    /// Dropped with the connection; ends the process.
    pub guard: Box<dyn Send + Sync>,
}

pub trait Connect: Send + Sync {
    /// Called inside a tokio runtime.
    fn connect(&self, settings: &Settings) -> Result<Connection>;
}

/// The command that starts the service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
}

fn serve(program: PathBuf, before: &[&str]) -> Launch {
    let args = before.iter().copied().chain(["-m", "rustbar_edgar", "serve"]);
    Launch { program, args: args.map(String::from).collect() }
}

fn venv_python(project: &Path) -> PathBuf {
    let venv = project.join(".venv");
    if cfg!(windows) { venv.join("Scripts").join("python.exe") } else { venv.join("bin").join("python") }
}

/// `chosen` is `RUSTBAR_PYTHON`; then a `python/.venv` in or above each of
/// `starts`; then `uv run` for the first `python/pyproject.toml` found.
fn find_from(chosen: Option<PathBuf>, starts: &[PathBuf]) -> Option<Launch> {
    if let Some(program) = chosen {
        return Some(serve(program, &[]));
    }
    let projects = || starts.iter().flat_map(|s| s.ancestors()).map(|dir| dir.join("python"));
    if let Some(python) = projects().map(|p| venv_python(&p)).find(|p| p.is_file()) {
        return Some(serve(python, &[]));
    }
    let project = projects().find(|p| p.join("pyproject.toml").is_file())?;
    let project = project.to_string_lossy();
    Some(serve("uv".into(), &["run", "--frozen", "--no-dev", "--project", &project, "python"]))
}

pub fn find_launch() -> Option<Launch> {
    let chosen = std::env::var_os("RUSTBAR_PYTHON").filter(|v| !v.is_empty()).map(PathBuf::from);
    let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let starts: Vec<PathBuf> = exe.into_iter().chain(std::env::current_dir().ok()).collect();
    find_from(chosen, &starts)
}

/// The real service. `None` looks for it at each start.
#[derive(Default)]
pub struct Service(pub Option<Launch>);

fn lines<R>(from: R, mut take: impl FnMut(String) -> bool + Send + 'static)
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut reader = BufReader::new(from);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if !take(String::from_utf8_lossy(&line).trim_end().to_string()) {
                        break;
                    }
                }
            }
        }
    });
}

impl Connect for Service {
    fn connect(&self, settings: &Settings) -> Result<Connection> {
        let unavailable = |message: String| Error::new(ErrorKind::Unavailable, message);
        let launch = self.0.clone().or_else(find_launch).ok_or_else(|| {
            unavailable("The EDGAR data service was not found. Set RUSTBAR_PYTHON or run 'uv sync' in the python folder.".into())
        })?;
        let mut command = Command::new(&launch.program);
        command
            .args(&launch.args)
            .envs(settings.env())
            .env("PYTHONUTF8", "1")
            .env("PYTHONUNBUFFERED", "1")
            // Inherited, it has Python compile edgartools anew at every start.
            .env_remove("PYTHONDONTWRITEBYTECODE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        let mut child = command.spawn().map_err(|e| {
            unavailable(format!("Could not start the EDGAR data service ({}): {e}", launch.program.display()))
        })?;
        #[cfg(windows)]
        let job = child.raw_handle().and_then(job::Job::holding);
        let (Some(mut stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(unavailable("The EDGAR data service has no pipes.".into()));
        };

        let (send, mut requests) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(mut line) = requests.recv().await {
                line.push('\n');
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });
        let (answers, receive) = mpsc::unbounded_channel();
        lines(stdout, move |line| answers.send(line).is_ok());
        let log = Arc::new(Mutex::new(VecDeque::new()));
        let tail = log.clone();
        lines(stderr, move |line| {
            let mut tail = tail.lock();
            if tail.len() >= 20 {
                tail.pop_front();
            }
            tail.push_back(line);
            true
        });

        #[cfg(windows)]
        let guard = Box::new((child, job));
        // Elsewhere the end of stdin ends the service when the app is gone.
        #[cfg(not(windows))]
        let guard = Box::new(child);
        Ok(Connection { send, receive, log, guard })
    }
}

/// A job object: Windows kills everything in it when the last handle closes,
/// so the service (and what `uv` started) cannot outlive the app.
#[cfg(windows)]
mod job {
    use std::os::windows::io::RawHandle;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::*;

    pub struct Job(HANDLE);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn holding(process: RawHandle) -> Option<Job> {
            // SAFETY: plain calls; the struct is zeroed as the API allows and
            // its size is passed with it.
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return None;
                }
                let job = Job(handle);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                );
                (set != 0 && AssignProcessToJobObject(handle, process.cast()) != 0).then_some(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is ours and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finding_the_service() {
        let root = std::env::temp_dir().join(format!("rb-edgar-find-{}", std::process::id()));
        let project = root.join("python");
        let start = root.join("target").join("debug");
        std::fs::create_dir_all(&start).unwrap();
        std::fs::create_dir_all(venv_python(&project).parent().unwrap()).unwrap();
        std::fs::write(project.join("pyproject.toml"), "").unwrap();
        let starts = [start];

        let uv = find_from(None, &starts).unwrap();
        assert_eq!(uv.program, PathBuf::from("uv"));
        assert_eq!(uv.args[0], "run");

        std::fs::write(venv_python(&project), "").unwrap();
        let venv = find_from(None, &starts).unwrap();
        assert_eq!(venv.program, venv_python(&project));
        assert_eq!(venv.args, ["-m", "rustbar_edgar", "serve"]);

        let chosen = find_from(Some("py".into()), &starts).unwrap();
        assert_eq!(chosen.program, PathBuf::from("py"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
