use super::super::{write_asset, QUICKJS};
use super::Sources;
use crate::{Error, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
};
use tokio_util::sync::CancellationToken;

const SERVICE_RUNTIME: &str = include_str!("../../../cursor-service/runtime.mjs");
const NOTICES: &str = include_str!("../../../native-agent/THIRD_PARTY_LICENSES.txt");

type Request = (Value, oneshot::Sender<Result<Value>>);

pub(super) struct Process {
    pub pid: u32,
    input: mpsc::Sender<Request>,
    stop: CancellationToken,
    pub exited: CancellationToken,
}

fn service_command(dir: &Path, bundled: &Path) -> Result<tokio::process::Command> {
    std::fs::create_dir_all(dir)?;
    let script = dir.join("runtime.mjs");
    write_asset(&script, SERVICE_RUNTIME)?;
    write_asset(dir.join("isolate.mjs"), QUICKJS)?;
    write_asset(dir.join("THIRD_PARTY_LICENSES.txt"), NOTICES)?;
    let executable = if let Some(explicit) = std::env::var_os("CURSOR_BYOK_SERVICE_NODE") {
        let path = PathBuf::from(explicit);
        if !path.is_absolute() || !path.is_file() {
            return Err(Error::Config(
                "CURSOR_BYOK_SERVICE_NODE must name an absolute runtime executable".into(),
            ));
        }
        path
    } else if bundled.is_file() {
        bundled.to_owned()
    } else {
        super::super::node_on_path().ok_or_else(|| {
            Error::Config("No Node.js runtime available for the Cursor service".into())
        })?
    };
    let mut cmd = tokio::process::Command::new(executable);
    cmd.env_clear().current_dir(dir);
    for key in ["SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR", "LANG"] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.arg(script).env("ELECTRON_RUN_AS_NODE", "1");
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    Ok(cmd)
}

impl Process {
    pub async fn open(
        directory: &Path,
        app: &Path,
        bundled_node: &Path,
        sources: &Sources,
        preview: bool,
    ) -> Result<(Self, Value)> {
        let root = app.to_owned();
        let installation =
            tokio::task::spawn_blocking(move || super::installation::describe(&root))
                .await
                .map_err(|e| Error::Config(e.to_string()))?;
        let mut child = service_command(directory, bundled_node)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let pid = child
            .id()
            .ok_or_else(|| Error::Config("Cursor service did not start".into()))?;
        let mut stdin = child.stdin.take().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let (input, mut rx) = mpsc::channel::<Request>(16);
        let stop = CancellationToken::new();
        let exited = CancellationToken::new();
        let cancel = stop.clone();
        let finished = exited.clone();
        tokio::spawn(async move {
            let mut id = 0u64;
            loop {
                let request = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    _ = child.wait() => break,
                    request = rx.recv() => request,
                };
                let Some((mut request, sender)) = request else {
                    break;
                };
                if sender.is_closed() {
                    continue;
                }
                id += 1;
                request["id"] = json!(id);
                let exchange = async {
                    let mut buf = serde_json::to_vec(&request)?;
                    buf.push(b'\n');
                    stdin.write_all(&buf).await?;
                    stdin.flush().await?;
                    let line = lines
                        .next_line()
                        .await?
                        .ok_or_else(|| Error::Config("Cursor service closed its output".into()))?;
                    let reply: Value = serde_json::from_str(&line)?;
                    if reply["id"].as_u64() != Some(id) {
                        return Err(Error::Protocol(
                            "Cursor service response ID mismatch".into(),
                        ));
                    }
                    Ok(reply)
                };
                let received = tokio::select! {
                    _ = cancel.cancelled()=>break,
                    result = tokio::time::timeout(Duration::from_secs(10),exchange) =>
                        result.unwrap_or_else(|_|Err(Error::Config("Cursor service response timed out".into()))),
                };
                match received {
                    Ok(mut reply) => {
                        let result = if let Some(message) = reply["error"].as_str() {
                            Err(Error::Config(format!("Cursor service: {message}")))
                        } else if let Some(value) = reply.get_mut("result") {
                            Ok(value.take())
                        } else {
                            Err(Error::Protocol("Cursor service returned no result".into()))
                        };
                        let _ = sender.send(result);
                    }
                    Err(error) => {
                        let _ = sender.send(Err(error));
                        break;
                    }
                }
            }
            drop(stdin);
            if tokio::time::timeout(Duration::from_secs(2), child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
            finished.cancel();
        });
        let process = Self {
            pid,
            input,
            stop,
            exited,
        };
        let start = async {
            let checked = process
                .exchange(json!({
                    "init":sources, "installation":installation,
                    "event":{"type":"check", "version":2, "dryRun":true}
                }))
                .await?;
            super::ack(&checked)?;
            let mut event = json!({"type":"start","version":2});
            if preview {
                event["dryRun"] = json!(true);
            }
            super::ack(&process.event(event).await?)?;
            Ok(checked.get("report").cloned().unwrap_or(Value::Null))
        }
        .await;
        match start {
            Ok(report) => Ok((process, report)),
            Err(e) => {
                process.close().await;
                Err(e)
            }
        }
    }
    async fn exchange(&self, request: Value) -> Result<Value> {
        let (tx, rx) = oneshot::channel();
        self.input
            .send((request, tx))
            .await
            .map_err(|_| Error::Config("Cursor service is offline".into()))?;
        rx.await
            .map_err(|_| Error::Config("Cursor service stopped before replying".into()))?
    }
    pub async fn event(&self, event: Value) -> Result<Value> {
        self.exchange(json!({"event":event})).await
    }
    pub async fn close(&self) {
        self.stop.cancel();
        self.exited.cancelled().await;
    }
}
