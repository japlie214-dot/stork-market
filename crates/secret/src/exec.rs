use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};

/// What a finished tool said. `failed` holds its trimmed stderr when it did
/// not exit 0; `code` is -1 when a signal ended it.
pub(crate) struct Ran {
    pub stdout: String,
    pub code: i32,
    pub failed: Option<String>,
}

fn drain(r: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = r {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    })
}

/// Runs `name` with `args`, writing `stdin` to it: the secrets travel there,
/// never in args, which any user's ps can read.
pub(crate) fn run(name: &str, stdin: &str, args: &[&str]) -> Result<Ran> {
    let mut child = Command::new(name)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    if let Some(mut pipe) = child.stdin.take() {
        // A tool that exits without reading says why in its status.
        let _ = pipe.write_all(stdin.as_bytes());
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill()?;
            break child.wait()?;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    let stdout = text(out.join().unwrap_or_default());
    let stderr = text(err.join().unwrap_or_default());
    Ok(Ran {
        stdout,
        code: status.code().unwrap_or(-1),
        failed: (!status.success()).then(|| stderr.trim().to_owned()),
    })
}

// The OS tools keep the value base64'd: ASCII without spaces or quotes,
// whatever the user typed.
pub(crate) fn encode(v: &str) -> String {
    STANDARD.encode(v)
}

pub(crate) fn decode(s: &str) -> Result<String> {
    let clean: String = s.trim().chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
    Ok(String::from_utf8_lossy(&STANDARD.decode(clean)?).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_the_tools_encoding() {
        for v in ["", "plain", "with space \"and quotes\"\n", "密钥"] {
            assert_eq!(decode(&format!("{}\n", encode(v))).unwrap(), v);
        }
        assert_eq!(encode("plain"), "cGxhaW4=");
        assert!(decode("not base64!").is_err());
    }
}
