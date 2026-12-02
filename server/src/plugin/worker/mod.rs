//! Runs one long-lived, sandboxed Deno process per active plugin.
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use serde::Serialize;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin},
    sync::{mpsc, oneshot, Mutex, Notify},
};
use tokio_util::sync::CancellationToken;

use super::{
    catalog::PluginEntry,
    definition::{file_url, PluginDefinitionLoader},
    protocol::{HostMessage, WorkerMessage},
};
use crate::{network::NetworkClients, provider::CallRecorder, Error, Result};

const INVOCATION_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_NETWORK_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_STREAM_BYTES: u64 = 256 * 1024 * 1024;
const PLUGIN_EVENT_CHANNEL_CAPACITY: usize = 128;
const STREAM_BACKPRESSURE_HEADROOM: usize = 32;
const EVENTS_PER_LINE_HEADROOM: usize = 4;
const MAX_STREAM_READ_LINES: usize = 256;

/// 一次流式调用的输出:零或多个事件,然后恰好一个最终结果。
#[derive(Debug)]
pub enum WorkerStreamItem {
    Event(serde_json::Value),
    Result(Result<serde_json::Value>),
}

/// 一次插件流式调用的有界接收端:先按序消费事件,再交付唯一最终结果。
pub struct WorkerStream {
    events: mpsc::Receiver<serde_json::Value>,
    result: Option<oneshot::Receiver<Result<serde_json::Value>>>,
    space_available: Arc<Notify>,
    dropped: CancellationToken,
}

impl WorkerStream {
    pub async fn recv(&mut self) -> Option<WorkerStreamItem> {
        if let Some(event) = self.events.recv().await {
            self.space_available.notify_waiters();
            return Some(WorkerStreamItem::Event(event));
        }
        let result = self.result.as_mut()?;
        let outcome = result.await.ok();
        self.result = None;
        outcome.map(WorkerStreamItem::Result)
    }
}

impl Drop for WorkerStream {
    fn drop(&mut self) {
        self.dropped.cancel();
    }
}

struct PendingStream {
    events: mpsc::Sender<serde_json::Value>,
    result: oneshot::Sender<Result<serde_json::Value>>,
    cancellation: CancellationToken,
}

type Pending = Arc<Mutex<HashMap<String, PendingStream>>>;
type StreamLines = Arc<Mutex<mpsc::Receiver<Result<String>>>>;

#[derive(Clone)]
pub struct PluginWorker {
    inner: Arc<PluginWorkerInner>,
}

struct PluginWorkerInner {
    plugin_id: String,
    executable: PathBuf,
    directory: PathBuf,
    entry: PathBuf,
    loader: PluginDefinitionLoader,
    host: HostContext,
    process: Mutex<Option<WorkerProcess>>,
    pending: Pending,
}

struct WorkerProcess {
    child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
}

struct InvocationState {
    cancellation: CancellationToken,
    recorder: Option<CallRecorder>,
    recorder_claimed: AtomicBool,
    events: mpsc::WeakSender<serde_json::Value>,
    space_available: Arc<Notify>,
}

impl InvocationState {
    fn claim_recorder(&self) -> Option<CallRecorder> {
        self.recorder.as_ref().and_then(|recorder| {
            self.recorder_claimed
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .ok()
                .map(|_| recorder.clone())
        })
    }
}

#[derive(Clone)]
struct HostContext {
    plugin_id: String,
    network_hosts: Arc<HashSet<String>>,
    clients: NetworkClients,
    invocations: Arc<Mutex<HashMap<String, Arc<InvocationState>>>>,
    streams: Arc<Mutex<HashMap<String, StreamLines>>>,
}

impl PluginWorker {
    pub fn new(
        plugin: &PluginEntry,
        executable: PathBuf,
        loader: PluginDefinitionLoader,
        clients: NetworkClients,
    ) -> Self {
        let plugin_id = plugin.manifest.id.clone();
        Self {
            inner: Arc::new(PluginWorkerInner {
                host: HostContext {
                    plugin_id: plugin_id.clone(),
                    network_hosts: Arc::new(
                        plugin
                            .manifest
                            .permissions
                            .network
                            .iter()
                            .map(|host| host.to_ascii_lowercase())
                            .collect(),
                    ),
                    clients,
                    invocations: Arc::new(Mutex::new(HashMap::new())),
                    streams: Arc::new(Mutex::new(HashMap::new())),
                },
                plugin_id,
                executable,
                directory: plugin.directory.clone(),
                entry: plugin.entry.clone(),
                loader,
                process: Mutex::new(None),
                pending: Arc::new(Mutex::new(HashMap::new())),
            }),
        }
    }

    /// 一元调用:忽略事件,等待最终结果,受统一超时约束。
    pub async fn invoke(
        &self,
        method: &str,
        params: serde_json::Value,
        cancellation: CancellationToken,
    ) -> Result<serde_json::Value> {
        let mut items = self
            .invoke_streaming(method, params, cancellation, None)
            .await?;
        let result = tokio::time::timeout(INVOCATION_TIMEOUT, async {
            while let Some(item) = items.recv().await {
                if let WorkerStreamItem::Result(result) = item {
                    return result;
                }
            }
            Err(Error::Provider(format!(
                "plugin '{}' worker stopped",
                self.inner.plugin_id
            )))
        })
        .await;
        match result {
            Ok(result) => result,
            Err(_) => Err(Error::Provider(format!(
                "plugin '{}' invocation timed out",
                self.inner.plugin_id
            ))),
        }
    }

    /// 流式调用:事件按序转发,最终以恰好一个 Result 收尾。
    /// 取消通过传入的令牌传播到 Worker 与其挂起的宿主网络请求。
    pub async fn invoke_streaming<P: Serialize>(
        &self,
        method: &str,
        params: P,
        cancellation: CancellationToken,
        recorder: Option<CallRecorder>,
    ) -> Result<WorkerStream> {
        let id = uuid::Uuid::new_v4().to_string();
        let payload = encode_message(&HostMessage::Request {
            id: &id,
            method,
            params: &params,
        })?;
        let request_cancellation = CancellationToken::new();
        let (events_tx, events_rx) = mpsc::channel(PLUGIN_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = oneshot::channel();
        let space_available = Arc::new(Notify::new());
        let receiver_dropped = CancellationToken::new();
        self.inner.host.invocations.lock().await.insert(
            id.clone(),
            Arc::new(InvocationState {
                cancellation: request_cancellation.clone(),
                recorder,
                recorder_claimed: AtomicBool::new(false),
                events: events_tx.downgrade(),
                space_available: space_available.clone(),
            }),
        );
        self.inner.pending.lock().await.insert(
            id.clone(),
            PendingStream {
                events: events_tx,
                result: result_tx,
                cancellation: request_cancellation.clone(),
            },
        );
        let send_result = async {
            let stdin = self.stdin().await?;
            write_bytes(&stdin, &payload).await
        }
        .await;
        if let Err(error) = send_result {
            self.cleanup(&id).await;
            return Err(error);
        }

        // 取消监视:通知 Worker,同时中止该请求挂起的宿主网络调用。
        let inner = self.inner.clone();
        let request_id = id.clone();
        let watcher_dropped = receiver_dropped.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = cancellation.cancelled() => {},
                _ = watcher_dropped.cancelled() => {},
                _ = request_cancellation.cancelled() => {},
            }
            // A disconnected response may close the receiver before its cancellation is polled.
            // Both paths release upstream work; completed results have already left pending.
            request_cancellation.cancel();
            let pending = inner.pending.lock().await.remove(&request_id);
            if let Some(stream) = pending {
                let stdin = inner
                    .process
                    .lock()
                    .await
                    .as_ref()
                    .map(|process| process.stdin.clone());
                if let Some(stdin) = stdin {
                    let _ = write_message(&stdin, &HostMessage::cancel(&request_id)).await;
                }
                let _ = stream.result.send(Err(Error::Cancelled));
            }
            inner.host.invocations.lock().await.remove(&request_id);
        });
        Ok(WorkerStream {
            events: events_rx,
            result: Some(result_rx),
            space_available,
            dropped: receiver_dropped,
        })
    }

    pub async fn stop(&self) {
        if let Some(mut process) = self.inner.process.lock().await.take() {
            let _ = process.child.kill().await;
        }
        fail_pending(&self.inner.pending, "plugin worker stopped").await;
    }

    async fn cleanup(&self, id: &str) {
        self.inner.pending.lock().await.remove(id);
        self.inner.host.invocations.lock().await.remove(id);
    }

    async fn stdin(&self) -> Result<Arc<Mutex<ChildStdin>>> {
        let mut process = self.inner.process.lock().await;
        let dead = match process.as_mut() {
            Some(current) => current
                .child
                .try_wait()
                .map_err(|error| {
                    Error::Config(format!("cannot check plugin worker status: {error}"))
                })?
                .is_some(),
            None => true,
        };
        if dead {
            *process = Some(self.spawn().await?);
        }
        Ok(process
            .as_ref()
            .expect("plugin worker was started")
            .stdin
            .clone())
    }

    async fn spawn(&self) -> Result<WorkerProcess> {
        let entry_url = file_url(&self.inner.entry)?;
        let mut command = tokio::process::Command::new(&self.inner.executable);
        super::detach_console(&mut command);
        command
            .arg("run")
            .arg("--quiet")
            .arg("--no-config")
            .arg("--no-lock")
            .arg("--no-npm")
            .arg("--no-remote")
            .arg("--no-prompt")
            .arg(format!("--allow-read={}", self.inner.directory.display()))
            .arg(format!(
                "--allow-read={}",
                self.inner.loader.sdk_dir().display()
            ))
            .arg(format!(
                "--import-map={}",
                self.inner.loader.import_map().display()
            ))
            .arg(self.inner.loader.worker_path())
            .arg(entry_url.as_str())
            .env("DENO_DIR", self.inner.loader.deno_dir())
            .env("DENO_NO_UPDATE_CHECK", "1")
            .current_dir(&self.inner.directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| {
            Error::Config(format!(
                "cannot start plugin worker {}: {error}",
                self.inner.executable.display()
            ))
        })?;
        let stdin =
            Arc::new(Mutex::new(child.stdin.take().ok_or_else(|| {
                Error::Config("cannot open plugin worker stdin".into())
            })?));
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::Config("cannot open plugin worker stdout".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| Error::Config("cannot open plugin worker stderr".into()))?;
        spawn_stdout_reader(
            self.inner.plugin_id.clone(),
            stdout,
            stdin.clone(),
            self.inner.pending.clone(),
            self.inner.host.clone(),
        );
        spawn_stderr_reader(self.inner.plugin_id.clone(), stderr);
        Ok(WorkerProcess { child, stdin })
    }
}

fn spawn_stdout_reader<R, W>(
    plugin_id: String,
    stdout: R,
    stdin: Arc<Mutex<W>>,
    pending: Pending,
    host: HostContext,
) where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let message = match serde_json::from_str::<WorkerMessage>(&line) {
                Ok(message) => message,
                Err(error) => {
                    tracing::warn!(plugin = %plugin_id, %error, "plugin worker wrote an invalid message");
                    continue;
                }
            };
            match message {
                WorkerMessage::Result { id, result, error } => {
                    if let Some(stream) = pending.lock().await.remove(&id) {
                        let value = match error {
                            Some(error) => {
                                Err(Error::Provider(format!("plugin '{plugin_id}': {error}")))
                            }
                            None => Ok(result),
                        };
                        let _ = stream.result.send(value);
                        stream.cancellation.cancel();
                    }
                }
                WorkerMessage::Event { id, event } => {
                    let overflowed = {
                        let mut pending = pending.lock().await;
                        match pending.get(&id) {
                            Some(stream) => match stream.events.try_send(event) {
                                Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => None,
                                Err(mpsc::error::TrySendError::Full(_)) => pending.remove(&id),
                            },
                            None => None,
                        }
                    };
                    if let Some(stream) = overflowed {
                        stream.cancellation.cancel();
                        let _ = stream.result.send(Err(Error::Provider(format!(
                            "plugin '{plugin_id}' event queue overflowed: consumer fell behind"
                        ))));
                        let stdin = stdin.clone();
                        tokio::spawn(async move {
                            let _ = write_message(&stdin, &HostMessage::cancel(&id)).await;
                        });
                    }
                }
                WorkerMessage::HostCall {
                    id,
                    request_id,
                    method,
                    params,
                } => {
                    let host = host.clone();
                    let stdin = stdin.clone();
                    tokio::spawn(async move {
                        let result = host.call(&request_id, &method, params).await;
                        match result {
                            Ok(result) => {
                                let _ =
                                    write_message(&stdin, &HostMessage::host_result(&id, &result))
                                        .await;
                            }
                            Err(error) => {
                                let text = error.to_string();
                                let _ = write_message(&stdin, &HostMessage::host_error(&id, &text))
                                    .await;
                            }
                        }
                    });
                }
            }
        }
        fail_pending(&pending, &format!("plugin '{plugin_id}' worker exited")).await;
    });
}

fn spawn_stderr_reader(plugin_id: String, stderr: tokio::process::ChildStderr) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            tracing::warn!(plugin = %plugin_id, message = %line, "plugin worker stderr");
        }
    });
}

fn encode_message<P: Serialize + ?Sized>(message: &HostMessage<'_, P>) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(message)?;
    bytes.push(b'\n');
    Ok(bytes)
}

async fn write_bytes<W: AsyncWrite + Unpin>(stdin: &Arc<Mutex<W>>, bytes: &[u8]) -> Result<()> {
    let mut stdin = stdin.lock().await;
    stdin
        .write_all(bytes)
        .await
        .map_err(|error| Error::Config(format!("cannot write to plugin worker: {error}")))?;
    stdin
        .flush()
        .await
        .map_err(|error| Error::Config(format!("cannot flush plugin worker stdin: {error}")))?;
    Ok(())
}

async fn write_message<W: AsyncWrite + Unpin, P: Serialize + ?Sized>(
    stdin: &Arc<Mutex<W>>,
    message: &HostMessage<'_, P>,
) -> Result<()> {
    let bytes = encode_message(message)?;
    write_bytes(stdin, &bytes).await
}

async fn fail_pending(pending: &Pending, message: &str) {
    for (_, stream) in std::mem::take(&mut *pending.lock().await) {
        stream.cancellation.cancel();
        let _ = stream.result.send(Err(Error::Provider(message.into())));
    }
}

mod network;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    struct DuplexWorker {
        pending: Pending,
        host: HostContext,
        worker_stdout: tokio::io::DuplexStream,
        worker_stdin: tokio::io::BufReader<tokio::io::DuplexStream>,
        host_stdin: Arc<Mutex<tokio::io::DuplexStream>>,
        _dir: tempfile::TempDir,
    }

    impl DuplexWorker {
        async fn start() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::connect(&format!(
                "sqlite://{}",
                dir.path().join("test.db").display()
            ))
            .await
            .unwrap();
            let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
            let host = HostContext {
                plugin_id: "test-plugin".into(),
                network_hosts: Arc::new(HashSet::new()),
                clients: NetworkClients::new(store),
                invocations: Arc::new(Mutex::new(HashMap::new())),
                streams: Arc::new(Mutex::new(HashMap::new())),
            };
            let (host_stdout, worker_stdout) = tokio::io::duplex(256 * 1024);
            let (host_stdin_stream, worker_stdin_stream) = tokio::io::duplex(256 * 1024);
            let host_stdin = Arc::new(Mutex::new(host_stdin_stream));
            spawn_stdout_reader(
                "test-plugin".into(),
                host_stdout,
                host_stdin.clone(),
                pending.clone(),
                host.clone(),
            );
            Self {
                pending,
                host,
                worker_stdout,
                worker_stdin: tokio::io::BufReader::new(worker_stdin_stream),
                host_stdin,
                _dir: dir,
            }
        }

        async fn register_request(
            &self,
            id: &str,
            cancellation: CancellationToken,
        ) -> (WorkerStream, CancellationToken) {
            let request_cancellation = CancellationToken::new();
            let (events_tx, events_rx) = mpsc::channel(PLUGIN_EVENT_CHANNEL_CAPACITY);
            let (result_tx, result_rx) = oneshot::channel();
            let space_available = Arc::new(Notify::new());
            let receiver_dropped = CancellationToken::new();
            self.host.invocations.lock().await.insert(
                id.to_owned(),
                Arc::new(InvocationState {
                    cancellation: request_cancellation.clone(),
                    recorder: None,
                    recorder_claimed: AtomicBool::new(false),
                    events: events_tx.downgrade(),
                    space_available: space_available.clone(),
                }),
            );
            self.pending.lock().await.insert(
                id.to_owned(),
                PendingStream {
                    events: events_tx,
                    result: result_tx,
                    cancellation: request_cancellation.clone(),
                },
            );
            let pending = self.pending.clone();
            let host = self.host.clone();
            let stdin = self.host_stdin.clone();
            let request_id = id.to_owned();
            let watcher_dropped = receiver_dropped.clone();
            let watcher_cancel = request_cancellation.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = cancellation.cancelled() => {},
                    _ = watcher_dropped.cancelled() => {},
                    _ = watcher_cancel.cancelled() => {},
                }
                watcher_cancel.cancel();
                if let Some(stream) = pending.lock().await.remove(&request_id) {
                    let _ = write_message(&stdin, &HostMessage::cancel(&request_id)).await;
                    let _ = stream.result.send(Err(Error::Cancelled));
                }
                host.invocations.lock().await.remove(&request_id);
            });
            (
                WorkerStream {
                    events: events_rx,
                    result: Some(result_rx),
                    space_available,
                    dropped: receiver_dropped,
                },
                request_cancellation,
            )
        }

        async fn emit_worker_line(&mut self, value: serde_json::Value) {
            let mut bytes = serde_json::to_vec(&value).unwrap();
            bytes.push(b'\n');
            self.worker_stdout.write_all(&bytes).await.unwrap();
            self.worker_stdout.flush().await.unwrap();
        }

        async fn read_host_message(&mut self) -> serde_json::Value {
            let mut line = String::new();
            let read = tokio::time::timeout(
                Duration::from_secs(5),
                self.worker_stdin.read_line(&mut line),
            )
            .await
            .expect("timed out waiting for host message")
            .unwrap();
            assert!(read > 0, "host stdin closed unexpectedly");
            serde_json::from_str(&line).unwrap()
        }
        async fn wait_for_buffered(&self, id: &str, expected_buffered: usize) {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let buffered = {
                        let pending = self.pending.lock().await;
                        let stream = pending.get(id).expect("request must stay pending");
                        PLUGIN_EVENT_CHANNEL_CAPACITY - stream.events.capacity()
                    };
                    if buffered >= expected_buffered {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("timed out waiting for stdout reader to buffer events");
        }

        async fn fill_until_backpressure(
            &mut self,
            request_id: &str,
            stream_id: &str,
            call_seq: &mut usize,
        ) -> (usize, String) {
            let mut emitted = 0_usize;
            loop {
                let available = self.pending.lock().await[request_id].events.capacity();
                *call_seq += 1;
                let host_id = format!("{request_id}:host:{}", *call_seq);
                self.emit_worker_line(serde_json::json!({
                    "type": "host_call",
                    "id": host_id,
                    "requestId": request_id,
                    "method": "network.stream.read",
                    "params": { "streamId": stream_id }
                }))
                .await;
                if available < STREAM_BACKPRESSURE_HEADROOM {
                    // Send a FIFO probe host call on the same stdout pipe; receiving its reply
                    // guarantees the stalled stream.read was parsed and is genuinely paused.
                    *call_seq += 1;
                    let probe_id = format!("probe:host:{}", *call_seq);
                    self.emit_worker_line(serde_json::json!({
                        "type": "host_call",
                        "id": probe_id,
                        "requestId": "probe",
                        "method": "network.stream.close",
                        "params": { "streamId": "nonexistent" }
                    }))
                    .await;
                    let probe_reply = self.read_host_message().await;
                    assert_eq!(probe_reply["type"], "host_result", "{probe_reply}");
                    assert_eq!(probe_reply["id"], probe_id);
                    return (emitted, host_id);
                }
                let reply = self.read_host_message().await;
                assert_eq!(reply["type"], "host_result", "{reply}");
                assert_eq!(reply["id"], host_id);
                let lines = reply["result"]["lines"].as_array().unwrap();
                assert!(!lines.is_empty());
                for entry in lines {
                    self.emit_worker_line(serde_json::json!({
                        "type": "event",
                        "id": request_id,
                        "event": { "type": "text-delta", "text": entry }
                    }))
                    .await;
                    emitted += 1;
                }
                self.wait_for_buffered(request_id, emitted).await;
                assert!(
                    emitted <= PLUGIN_EVENT_CHANNEL_CAPACITY,
                    "backpressure must pause before overflowing capacity: emitted {emitted}"
                );
            }
        }
    }

    #[tokio::test]
    async fn slow_consumer_backpressure_bounds_queue_without_blocking_concurrent_request() {
        let mut harness = DuplexWorker::start().await;
        let (mut stream_a, _cancel_a) = harness
            .register_request("req-a", CancellationToken::new())
            .await;
        let (mut stream_b, _cancel_b) = harness
            .register_request("req-b", CancellationToken::new())
            .await;

        let (lines_a_tx, lines_a_rx) = mpsc::channel::<Result<String>>(256);
        let (lines_b_tx, lines_b_rx) = mpsc::channel::<Result<String>>(256);
        for index in 0..200_usize {
            lines_a_tx.send(Ok(format!("a-{index}"))).await.unwrap();
        }
        drop(lines_a_tx);
        for index in 0..20_usize {
            lines_b_tx.send(Ok(format!("b-{index}"))).await.unwrap();
        }
        drop(lines_b_tx);

        {
            let mut streams = harness.host.streams.lock().await;
            streams.insert("stream-a".into(), Arc::new(Mutex::new(lines_a_rx)));
            streams.insert("stream-b".into(), Arc::new(Mutex::new(lines_b_rx)));
        }

        // Drive Request A through network.stream.read while Consumer A never calls recv().
        let mut call_seq = 0_usize;
        let (emitted_a, stalled_host_id) = harness
            .fill_until_backpressure("req-a", "stream-a", &mut call_seq)
            .await;
        assert!(emitted_a > 0 && emitted_a <= PLUGIN_EVENT_CHANNEL_CAPACITY);

        // While Request A is completely stalled on backpressure, Request B runs to completion.
        let mut emitted_b = 0_usize;
        loop {
            call_seq += 1;
            let host_id = format!("req-b:host:{call_seq}");
            harness
                .emit_worker_line(serde_json::json!({
                    "type": "host_call",
                    "id": host_id,
                    "requestId": "req-b",
                    "method": "network.stream.read",
                    "params": { "streamId": "stream-b" }
                }))
                .await;
            let reply = harness.read_host_message().await;
            assert_eq!(reply["type"], "host_result", "{reply}");
            assert_eq!(reply["id"], host_id);
            for entry in reply["result"]["lines"].as_array().unwrap() {
                harness
                    .emit_worker_line(serde_json::json!({
                        "type": "event",
                        "id": "req-b",
                        "event": { "type": "text-delta", "text": entry }
                    }))
                    .await;
                emitted_b += 1;
            }
            if reply["result"]["done"] == true {
                break;
            }
        }
        assert_eq!(emitted_b, 20);
        harness
            .emit_worker_line(serde_json::json!({
                "type": "result",
                "id": "req-b",
                "result": { "status": "completed" }
            }))
            .await;

        let mut received_b = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(item) = stream_b.recv().await {
                match item {
                    WorkerStreamItem::Event(event) => {
                        received_b.push(event["text"].as_str().unwrap().to_owned());
                    }
                    WorkerStreamItem::Result(result) => {
                        assert_eq!(result.unwrap()["status"], "completed");
                        break;
                    }
                }
            }
        })
        .await
        .expect("request B must finish while request A is stalled");
        assert_eq!(
            received_b,
            (0..20).map(|i| format!("b-{i}")).collect::<Vec<_>>()
        );

        // Now resume Consumer A and verify all 200 events arrive in exact order.
        let consumer_a = tokio::spawn(async move {
            let mut received = Vec::new();
            while let Some(item) = stream_a.recv().await {
                match item {
                    WorkerStreamItem::Event(event) => {
                        received.push(event["text"].as_str().unwrap().to_owned());
                    }
                    WorkerStreamItem::Result(result) => {
                        assert_eq!(result.unwrap()["status"], "completed");
                        break;
                    }
                }
            }
            received
        });

        let mut pending_host_id = Some(stalled_host_id);
        loop {
            let host_id = match pending_host_id.take() {
                Some(id) => id,
                None => {
                    call_seq += 1;
                    let id = format!("req-a:host:{call_seq}");
                    harness
                        .emit_worker_line(serde_json::json!({
                            "type": "host_call",
                            "id": id,
                            "requestId": "req-a",
                            "method": "network.stream.read",
                            "params": { "streamId": "stream-a" }
                        }))
                        .await;
                    id
                }
            };
            let reply = harness.read_host_message().await;
            assert_eq!(reply["type"], "host_result", "{reply}");
            assert_eq!(reply["id"], host_id);
            for entry in reply["result"]["lines"].as_array().unwrap() {
                harness
                    .emit_worker_line(serde_json::json!({
                        "type": "event",
                        "id": "req-a",
                        "event": { "type": "text-delta", "text": entry }
                    }))
                    .await;
            }
            if reply["result"]["done"] == true {
                break;
            }
        }
        harness
            .emit_worker_line(serde_json::json!({
                "type": "result",
                "id": "req-a",
                "result": { "status": "completed" }
            }))
            .await;

        let received_a = tokio::time::timeout(Duration::from_secs(5), consumer_a)
            .await
            .expect("request A must complete after consumer resumes")
            .unwrap();
        assert_eq!(
            received_a,
            (0..200).map(|i| format!("a-{i}")).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn burst_overflow_without_stream_read_fails_and_cancels_only_slow_request() {
        let mut harness = DuplexWorker::start().await;
        let (mut stream_a, cancel_a) = harness
            .register_request("req-a", CancellationToken::new())
            .await;
        let (mut stream_b, _cancel_b) = harness
            .register_request("req-b", CancellationToken::new())
            .await;

        // Emit more events than the bounded queue allows for Request A without reading.
        for index in 0..(PLUGIN_EVENT_CHANNEL_CAPACITY + 20) {
            harness
                .emit_worker_line(serde_json::json!({
                    "type": "event",
                    "id": "req-a",
                    "event": { "type": "text-delta", "text": format!("burst-{index}") }
                }))
                .await;
        }
        // Immediately follow with Request B on the same stdout stream.
        harness
            .emit_worker_line(serde_json::json!({
                "type": "event",
                "id": "req-b",
                "event": { "type": "text-delta", "text": "ok-b" }
            }))
            .await;
        harness
            .emit_worker_line(serde_json::json!({
                "type": "result",
                "id": "req-b",
                "result": { "status": "completed" }
            }))
            .await;

        // Request B completes immediately without Consumer A ever draining.
        let event_b = tokio::time::timeout(Duration::from_secs(5), stream_b.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(event_b, WorkerStreamItem::Event(ref v) if v["text"] == "ok-b"));
        let result_b = tokio::time::timeout(Duration::from_secs(5), stream_b.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(result_b, WorkerStreamItem::Result(Ok(ref v)) if v["status"] == "completed")
        );

        // Request A was cancelled on both worker stdin and host cancellation token.
        let cancel_msg = harness.read_host_message().await;
        assert_eq!(
            cancel_msg,
            serde_json::json!({ "type": "cancel", "id": "req-a" })
        );
        tokio::time::timeout(Duration::from_secs(5), cancel_a.cancelled())
            .await
            .expect("overflow must cancel host request token");

        // Draining Request A returns exactly the bounded prefix followed by an explicit overflow error.
        let mut buffered_count = 0_usize;
        let terminal = loop {
            match tokio::time::timeout(Duration::from_secs(5), stream_a.recv())
                .await
                .unwrap()
                .expect("stream A must yield a terminal overflow error")
            {
                WorkerStreamItem::Event(_) => buffered_count += 1,
                WorkerStreamItem::Result(result) => break result,
            }
        };
        assert_eq!(buffered_count, PLUGIN_EVENT_CHANNEL_CAPACITY);
        let error = terminal.expect_err("overflow must fail the slow request");
        assert!(
            error.to_string().contains("overflow"),
            "unexpected overflow error: {error}"
        );
    }

    #[tokio::test]
    async fn dropping_or_cancelling_slow_consumer_unblocks_backpressure_and_cleans_up() {
        for explicit_cancel in [false, true] {
            let mut harness = DuplexWorker::start().await;
            let cancellation = CancellationToken::new();
            let (mut stream_a, cancel_a) = harness
                .register_request("req-a", cancellation.clone())
                .await;

            let (lines_tx, lines_rx) = mpsc::channel::<Result<String>>(256);
            for index in 0..200_usize {
                lines_tx.send(Ok(format!("line-{index}"))).await.unwrap();
            }
            harness
                .host
                .streams
                .lock()
                .await
                .insert("stream-a".into(), Arc::new(Mutex::new(lines_rx)));

            // Fill Request A until its stream.read pauses on backpressure.
            let mut call_seq = 0_usize;
            let (_, stalled_host_id) = harness
                .fill_until_backpressure("req-a", "stream-a", &mut call_seq)
                .await;

            if explicit_cancel {
                cancellation.cancel();
                // Drain remaining buffered items and confirm Cancelled terminal result arrives.
                let terminal = tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        if let WorkerStreamItem::Result(result) = stream_a.recv().await.unwrap() {
                            return result;
                        }
                    }
                })
                .await
                .unwrap();
                assert!(matches!(terminal, Err(Error::Cancelled)));
            }
            drop(stream_a);

            // Expect both a Cancel message and a host_error for the stalled stream.read (in either order).
            let mut saw_cancel = false;
            let mut saw_host_error = false;
            for _ in 0..2 {
                let message = harness.read_host_message().await;
                if message["type"] == "cancel" && message["id"] == "req-a" {
                    saw_cancel = true;
                } else if message["type"] == "host_error" && message["id"] == stalled_host_id {
                    saw_host_error = true;
                } else {
                    panic!("unexpected host message after cancel/drop: {message}");
                }
            }
            assert!(saw_cancel && saw_host_error);
            assert!(cancel_a.is_cancelled());

            // Both streams and invocations maps must be completely cleaned up.
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let streams_empty = harness.host.streams.lock().await.is_empty();
                    let invocations_empty = harness.host.invocations.lock().await.is_empty();
                    if streams_empty && invocations_empty {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("host streams and invocations must clean up after slow consumer drop/cancel");
            // A subsequent request on the same worker must remain unaffected.
            let (mut stream_b, _) = harness
                .register_request("req-b", CancellationToken::new())
                .await;
            harness
                .emit_worker_line(serde_json::json!({
                    "type": "event",
                    "id": "req-b",
                    "event": { "type": "text-delta", "text": "healthy" }
                }))
                .await;
            harness
                .emit_worker_line(serde_json::json!({
                    "type": "result",
                    "id": "req-b",
                    "result": { "status": "completed" }
                }))
                .await;
            let event_b = tokio::time::timeout(Duration::from_secs(5), stream_b.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(event_b, WorkerStreamItem::Event(ref v) if v["text"] == "healthy"));
            let result_b = tokio::time::timeout(Duration::from_secs(5), stream_b.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(
                matches!(result_b, WorkerStreamItem::Result(Ok(ref v)) if v["status"] == "completed")
            );
            drop(lines_tx);
        }
    }
}
