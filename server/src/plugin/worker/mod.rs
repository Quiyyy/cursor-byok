//! Runs one on-demand, sandboxed Deno process per active plugin.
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
    sync::{mpsc, oneshot, watch, Mutex, Notify},
};
use tokio_util::sync::CancellationToken;

use super::{
    catalog::PluginEntry,
    definition::{file_url, PluginDefinitionLoader},
    protocol::{HostMessage, WorkerMessage},
};
use crate::{network::NetworkClients, provider::CallRecorder, Error, Result};

const INVOCATION_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const WORKER_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_NETWORK_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_STREAM_BYTES: u64 = 256 * 1024 * 1024;
const PLUGIN_EVENT_CHANNEL_CAPACITY: usize = 512;
const STREAM_BACKPRESSURE_MIN_AVAILABLE: usize = 384;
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
    cancellation: CancellationToken,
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
        self.cancellation.cancel();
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
    network_hosts: Arc<HashSet<String>>,
    clients: NetworkClients,
    process: Mutex<Option<WorkerProcess>>,
    active_uses: watch::Sender<usize>,
}

/// Holds a plugin across a call or a multi-step host operation such as OAuth.
pub(super) struct WorkerLease(watch::Sender<usize>);

impl Drop for WorkerLease {
    fn drop(&mut self) {
        self.0.send_if_modified(|uses| {
            *uses -= 1;
            *uses == 0
        });
    }
}

struct WorkerProcess {
    child: Child,
    session: Arc<WorkerSession>,
}

impl WorkerProcess {
    async fn stop(mut self) {
        let _ = self.child.kill().await;
        fail_pending(&self.session, "plugin worker stopped").await;
    }
}

/// 单次 Deno 子进程实例独占的运行时状态;重启后新旧进程互不干扰。
struct WorkerSession<W = ChildStdin> {
    stdin: Arc<Mutex<W>>,
    pending: Pending,
    host: HostContext,
    exited: AtomicBool,
}

type RegisteredStream = (
    mpsc::Receiver<serde_json::Value>,
    oneshot::Receiver<Result<serde_json::Value>>,
    Arc<Notify>,
);

impl<W> WorkerSession<W> {
    fn new(
        plugin_id: String,
        network_hosts: Arc<HashSet<String>>,
        clients: NetworkClients,
        stdin: W,
    ) -> Arc<Self> {
        Arc::new(Self {
            stdin: Arc::new(Mutex::new(stdin)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            host: HostContext {
                plugin_id,
                network_hosts,
                clients,
                invocations: Arc::new(Mutex::new(HashMap::new())),
                streams: Arc::new(Mutex::new(HashMap::new())),
            },
            exited: AtomicBool::new(false),
        })
    }

    /// 在持锁检查 `exited` 后原子登记一次调用,确保与 `fail_pending` 之间不存在孤儿条目窗口。
    async fn try_register(
        &self,
        id: &str,
        cancellation: CancellationToken,
        recorder: Option<CallRecorder>,
    ) -> std::result::Result<RegisteredStream, Option<CallRecorder>> {
        let mut pending = self.pending.lock().await;
        if self.exited.load(Ordering::Acquire) {
            return Err(recorder);
        }
        let (events_tx, events_rx) = mpsc::channel(PLUGIN_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = oneshot::channel();
        let space_available = Arc::new(Notify::new());
        self.host.invocations.lock().await.insert(
            id.to_owned(),
            Arc::new(InvocationState {
                cancellation: cancellation.clone(),
                recorder,
                recorder_claimed: AtomicBool::new(false),
                events: events_tx.downgrade(),
                space_available: space_available.clone(),
            }),
        );
        pending.insert(
            id.to_owned(),
            PendingStream {
                events: events_tx,
                result: result_tx,
                cancellation,
            },
        );
        Ok((events_rx, result_rx, space_available))
    }

    async fn cleanup(&self, id: &str) {
        self.pending.lock().await.remove(id);
        self.host.invocations.lock().await.remove(id);
    }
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
        Self::with_idle_timeout(plugin, executable, loader, clients, WORKER_IDLE_TIMEOUT)
    }

    pub(super) fn with_idle_timeout(
        plugin: &PluginEntry,
        executable: PathBuf,
        loader: PluginDefinitionLoader,
        clients: NetworkClients,
        idle_timeout: Duration,
    ) -> Self {
        let plugin_id = plugin.manifest.id.clone();
        let (active_uses, changes) = watch::channel(0);
        let inner = Arc::new(PluginWorkerInner {
            plugin_id,
            executable,
            directory: plugin.directory.clone(),
            entry: plugin.entry.clone(),
            loader,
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
            process: Mutex::new(None),
            active_uses,
        });
        tokio::spawn(reap_idle_worker(
            Arc::downgrade(&inner),
            changes,
            idle_timeout,
        ));
        Self { inner }
    }

    pub(super) fn keep_alive(&self) -> WorkerLease {
        self.inner.active_uses.send_if_modified(|uses| {
            *uses += 1;
            *uses == 1
        });
        WorkerLease(self.inner.active_uses.clone())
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
        let lease = self.keep_alive();
        let id = uuid::Uuid::new_v4().to_string();
        let payload = encode_message(&HostMessage::Request {
            id: &id,
            method,
            params: &params,
        })?;
        let request_cancellation = cancellation.child_token();
        let (session, events_rx, result_rx, space_available) = {
            let mut attempt_recorder = recorder;
            let mut registered = None;
            for _ in 0..2 {
                let session = self.session().await?;
                match session
                    .try_register(&id, request_cancellation.clone(), attempt_recorder.take())
                    .await
                {
                    Ok((events_rx, result_rx, space_available)) => {
                        registered = Some((session, events_rx, result_rx, space_available));
                        break;
                    }
                    Err(returned_recorder) => {
                        attempt_recorder = returned_recorder;
                    }
                }
            }
            registered.ok_or_else(|| {
                Error::Provider(format!("plugin '{}' worker exited", self.inner.plugin_id))
            })?
        };
        if let Err(error) = write_bytes(&session.stdin, &payload).await {
            request_cancellation.cancel();
            session.cleanup(&id).await;
            return Err(error);
        }

        // 取消监视:通知所属子进程 Worker,同时中止该请求挂起的宿主网络调用。
        // request_cancellation 既是外部 cancellation 的子令牌(父取消时同步级联),
        // 也在 WorkerStream Drop 时直接触发,子取消不会反向取消外部令牌。
        let request_id = id.clone();
        let watcher_cancellation = request_cancellation.clone();
        tokio::spawn(async move {
            let _lease = lease;
            watcher_cancellation.cancelled().await;
            let pending = session.pending.lock().await.remove(&request_id);
            if let Some(stream) = pending {
                if !session.exited.load(Ordering::Acquire) {
                    let _ = write_message(&session.stdin, &HostMessage::cancel(&request_id)).await;
                }
                let _ = stream.result.send(Err(Error::Cancelled));
            }
            session.host.invocations.lock().await.remove(&request_id);
        });
        Ok(WorkerStream {
            events: events_rx,
            result: Some(result_rx),
            space_available,
            cancellation: request_cancellation,
        })
    }

    pub async fn stop(&self) {
        let process = self.inner.process.lock().await.take();
        if let Some(process) = process {
            process.stop().await;
        }
    }

    #[cfg(test)]
    pub(super) async fn process_id(&self) -> Option<u32> {
        self.inner.process.lock().await.as_ref()?.child.id()
    }

    async fn session(&self) -> Result<Arc<WorkerSession>> {
        let mut process = self.inner.process.lock().await;
        let dead = match process.as_mut() {
            Some(current) => {
                current.session.exited.load(Ordering::Acquire)
                    || current
                        .child
                        .try_wait()
                        .map_err(|error| {
                            Error::Config(format!("cannot check plugin worker status: {error}"))
                        })?
                        .is_some()
            }
            None => true,
        };
        if dead {
            *process = Some(self.spawn().await?);
        }
        Ok(process
            .as_ref()
            .expect("plugin worker was started")
            .session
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
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error::Config("cannot open plugin worker stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::Config("cannot open plugin worker stdout".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| Error::Config("cannot open plugin worker stderr".into()))?;
        let session = WorkerSession::new(
            self.inner.plugin_id.clone(),
            self.inner.network_hosts.clone(),
            self.inner.clients.clone(),
            stdin,
        );
        spawn_stdout_reader(self.inner.plugin_id.clone(), stdout, session.clone());
        spawn_stderr_reader(self.inner.plugin_id.clone(), stderr);
        Ok(WorkerProcess { child, session })
    }
}

async fn reap_idle_worker(
    worker: std::sync::Weak<PluginWorkerInner>,
    mut uses: watch::Receiver<usize>,
    idle_timeout: Duration,
) {
    while uses.wait_for(|&count| count == 0).await.is_ok() {
        match tokio::time::timeout(idle_timeout, uses.changed()).await {
            Ok(Ok(())) => continue,
            Ok(Err(_)) => return,
            Err(_) => {}
        }
        let Some(inner) = worker.upgrade() else {
            return;
        };
        let process = {
            let mut slot = inner.process.lock().await;
            // A new caller takes its lease before acquiring this same process lock.
            // A completed acquire/release also invalidates the old idle deadline.
            if uses.has_changed().unwrap_or(true) {
                continue;
            }
            slot.take()
        };
        drop(inner);
        if let Some(process) = process {
            process.stop().await;
        }
        // Dormant plugins have no timer until the next use.
        if uses.changed().await.is_err() {
            return;
        }
    }
}

fn spawn_stdout_reader<R, W>(plugin_id: String, stdout: R, session: Arc<WorkerSession<W>>)
where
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
                    if let Some(stream) = session.pending.lock().await.remove(&id) {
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
                        let mut pending = session.pending.lock().await;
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
                        let stdin = session.stdin.clone();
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
                    let host = session.host.clone();
                    let stdin = session.stdin.clone();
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
        fail_pending(&session, &format!("plugin '{plugin_id}' worker exited")).await;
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

async fn fail_pending<W>(session: &WorkerSession<W>, message: &str) {
    let streams = {
        let mut pending = session.pending.lock().await;
        session.exited.store(true, Ordering::Release);
        std::mem::take(&mut *pending)
    };
    for stream in streams.values() {
        stream.cancellation.cancel();
    }
    for state in std::mem::take(&mut *session.host.invocations.lock().await).into_values() {
        state.cancellation.cancel();
    }
    session.host.streams.lock().await.clear();
    for stream in streams.into_values() {
        let _ = stream.result.send(Err(Error::Provider(message.into())));
    }
}

mod network;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    struct DuplexWorker {
        session: Arc<WorkerSession<tokio::io::DuplexStream>>,
        worker_stdout: tokio::io::DuplexStream,
        worker_stdin: tokio::io::BufReader<tokio::io::DuplexStream>,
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
            let (host_stdout, worker_stdout) = tokio::io::duplex(256 * 1024);
            let (host_stdin_stream, worker_stdin_stream) = tokio::io::duplex(256 * 1024);
            let session = WorkerSession::new(
                "test-plugin".into(),
                Arc::new(HashSet::new()),
                NetworkClients::new(store),
                host_stdin_stream,
            );
            spawn_stdout_reader("test-plugin".into(), host_stdout, session.clone());
            Self {
                session,
                worker_stdout,
                worker_stdin: tokio::io::BufReader::new(worker_stdin_stream),
                _dir: dir,
            }
        }

        async fn register_request(
            &self,
            id: &str,
            cancellation: CancellationToken,
        ) -> (WorkerStream, CancellationToken) {
            let request_cancellation = cancellation.child_token();
            let (events_rx, result_rx, space_available) = self
                .session
                .try_register(id, request_cancellation.clone(), None)
                .await
                .ok()
                .expect("active session must accept registration");
            let session = self.session.clone();
            let request_id = id.to_owned();
            let watcher_cancel = request_cancellation.clone();
            tokio::spawn(async move {
                watcher_cancel.cancelled().await;
                if let Some(stream) = session.pending.lock().await.remove(&request_id) {
                    if !session.exited.load(Ordering::Acquire) {
                        let _ =
                            write_message(&session.stdin, &HostMessage::cancel(&request_id)).await;
                    }
                    let _ = stream.result.send(Err(Error::Cancelled));
                }
                session.host.invocations.lock().await.remove(&request_id);
            });
            (
                WorkerStream {
                    events: events_rx,
                    result: Some(result_rx),
                    space_available,
                    cancellation: request_cancellation.clone(),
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
                        let pending = self.session.pending.lock().await;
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
                let available = self.session.pending.lock().await[request_id]
                    .events
                    .capacity();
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
                if available < STREAM_BACKPRESSURE_MIN_AVAILABLE {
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
        let total_a = PLUGIN_EVENT_CHANNEL_CAPACITY + 100;
        let producer_a = tokio::spawn(async move {
            for index in 0..total_a {
                if lines_a_tx.send(Ok(format!("a-{index}"))).await.is_err() {
                    break;
                }
            }
        });
        for index in 0..20_usize {
            lines_b_tx.send(Ok(format!("b-{index}"))).await.unwrap();
        }
        drop(lines_b_tx);

        {
            let mut streams = harness.session.host.streams.lock().await;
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

        // Now resume Consumer A and verify all events arrive in exact order.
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

        producer_a.await.unwrap();
        let received_a = tokio::time::timeout(Duration::from_secs(5), consumer_a)
            .await
            .expect("request A must complete after consumer resumes")
            .unwrap();
        assert_eq!(
            received_a,
            (0..total_a).map(|i| format!("a-{i}")).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn actual_event_backpressure_prevents_multi_tool_batch_overflow_without_blocking_concurrent_request(
    ) {
        const WORKER_BACKPRESSURE_CHECK_INTERVAL: usize = 32;

        let mut harness = DuplexWorker::start().await;
        let (mut stream_a, cancel_a) = harness
            .register_request("req-a", CancellationToken::new())
            .await;
        let (mut stream_b, _cancel_b) = harness
            .register_request("req-b", CancellationToken::new())
            .await;

        // Pre-fill Request A right to the high-watermark (128 buffered, 384 available) so
        // network.stream.read approves reading a full batch.
        let prefill = PLUGIN_EVENT_CHANNEL_CAPACITY - STREAM_BACKPRESSURE_MIN_AVAILABLE;
        let mut expected_a = Vec::new();
        for index in 0..prefill {
            let text = format!("pre-{index}");
            harness
                .emit_worker_line(serde_json::json!({
                    "type": "event",
                    "id": "req-a",
                    "event": { "type": "text-delta", "text": text }
                }))
                .await;
            expected_a.push(text);
        }
        harness.wait_for_buffered("req-a", prefill).await;

        // Enqueue 25 Gemini-style SSE frames (6 parallel tool calls = 18 events/frame) interleaved
        // with 25 blank lines = 50 lines producing 450 events in ONE stream.read batch.
        // Without actual-event backpressure, 128 + 450 = 578 > 512 would falsely overflow.
        let (lines_a_tx, lines_a_rx) = mpsc::channel::<Result<String>>(256);
        for frame in 0..25_usize {
            lines_a_tx.send(Ok(format!("frame-{frame}"))).await.unwrap();
            lines_a_tx.send(Ok(String::new())).await.unwrap();
        }
        drop(lines_a_tx);
        let (lines_b_tx, lines_b_rx) = mpsc::channel::<Result<String>>(256);
        lines_b_tx.send(Ok("b-0".into())).await.unwrap();
        lines_b_tx.send(Ok("b-1".into())).await.unwrap();
        drop(lines_b_tx);
        {
            let mut streams = harness.session.host.streams.lock().await;
            streams.insert("stream-a".into(), Arc::new(Mutex::new(lines_a_rx)));
            streams.insert("stream-b".into(), Arc::new(Mutex::new(lines_b_rx)));
        }

        harness
            .emit_worker_line(serde_json::json!({
                "type": "host_call",
                "id": "a:read:1",
                "requestId": "req-a",
                "method": "network.stream.read",
                "params": { "streamId": "stream-a" }
            }))
            .await;
        let reply = harness.read_host_message().await;
        assert_eq!(reply["type"], "host_result", "{reply}");
        assert_eq!(reply["id"], "a:read:1");
        let chunk_lines: Vec<String> = reply["result"]["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(chunk_lines.len(), 50);

        // Mirror worker.ts streamLines(): emit 18 events per non-empty frame and trigger
        // network.stream.backpressure once emittedSinceCheck >= 32.
        let mut emitted_since_check = 0_usize;
        let mut next_line_index = 0_usize;
        let stalled_bp_id = loop {
            let line = &chunk_lines[next_line_index];
            next_line_index += 1;
            if !line.is_empty() {
                for ev in 0..18_usize {
                    let text = format!("{line}:ev-{ev}");
                    harness
                        .emit_worker_line(serde_json::json!({
                            "type": "event",
                            "id": "req-a",
                            "event": { "type": "text-delta", "text": text }
                        }))
                        .await;
                    expected_a.push(text);
                    emitted_since_check += 1;
                }
            }
            if emitted_since_check >= WORKER_BACKPRESSURE_CHECK_INTERVAL
                && next_line_index < chunk_lines.len()
            {
                emitted_since_check = 0;
                harness.wait_for_buffered("req-a", expected_a.len()).await;
                let bp_id = format!("a:bp:{next_line_index}");
                harness
                    .emit_worker_line(serde_json::json!({
                        "type": "host_call",
                        "id": bp_id,
                        "requestId": "req-a",
                        "method": "network.stream.backpressure",
                        "params": {}
                    }))
                    .await;
                break bp_id;
            }
        };
        assert!(!cancel_a.is_cancelled());
        assert!(expected_a.len() < PLUGIN_EVENT_CHANNEL_CAPACITY);

        // Verify Request A is genuinely paused inside network.stream.backpressure while
        // concurrent Request B completes stream.read + backpressure + events + Result freely.
        harness
            .emit_worker_line(serde_json::json!({
                "type": "host_call",
                "id": "b:read:1",
                "requestId": "req-b",
                "method": "network.stream.read",
                "params": { "streamId": "stream-b" }
            }))
            .await;
        let b_reply = harness.read_host_message().await;
        assert_eq!(b_reply["type"], "host_result", "{b_reply}");
        assert_eq!(b_reply["id"], "b:read:1");
        for entry in b_reply["result"]["lines"].as_array().unwrap() {
            harness
                .emit_worker_line(serde_json::json!({
                    "type": "event",
                    "id": "req-b",
                    "event": { "type": "text-delta", "text": entry }
                }))
                .await;
        }
        harness
            .emit_worker_line(serde_json::json!({
                "type": "host_call",
                "id": "b:bp:1",
                "requestId": "req-b",
                "method": "network.stream.backpressure",
                "params": {}
            }))
            .await;
        let b_bp = harness.read_host_message().await;
        assert_eq!(b_bp["type"], "host_result", "{b_bp}");
        assert_eq!(b_bp["id"], "b:bp:1");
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
        .expect("request B must finish while request A is paused on backpressure");
        assert_eq!(received_b, vec!["b-0", "b-1"]);

        // Now resume Consumer A and drive the remainder of the single 50-line batch with
        // actual-event backpressure checks every 32 emitted events.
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

        let bp_reply = harness.read_host_message().await;
        assert_eq!(bp_reply["type"], "host_result", "{bp_reply}");
        assert_eq!(bp_reply["id"], stalled_bp_id);

        while next_line_index < chunk_lines.len() {
            let line = &chunk_lines[next_line_index];
            next_line_index += 1;
            if !line.is_empty() {
                for ev in 0..18_usize {
                    let text = format!("{line}:ev-{ev}");
                    harness
                        .emit_worker_line(serde_json::json!({
                            "type": "event",
                            "id": "req-a",
                            "event": { "type": "text-delta", "text": text }
                        }))
                        .await;
                    expected_a.push(text);
                    emitted_since_check += 1;
                }
            }
            if emitted_since_check >= WORKER_BACKPRESSURE_CHECK_INTERVAL
                && next_line_index < chunk_lines.len()
            {
                emitted_since_check = 0;
                let bp_id = format!("a:bp:{next_line_index}");
                harness
                    .emit_worker_line(serde_json::json!({
                        "type": "host_call",
                        "id": bp_id,
                        "requestId": "req-a",
                        "method": "network.stream.backpressure",
                        "params": {}
                    }))
                    .await;
                let reply = harness.read_host_message().await;
                assert_eq!(reply["type"], "host_result", "{reply}");
                assert_eq!(reply["id"], bp_id);
            }
        }

        harness
            .emit_worker_line(serde_json::json!({
                "type": "event",
                "id": "req-a",
                "event": { "type": "text-delta", "text": "terminal" }
            }))
            .await;
        expected_a.push("terminal".into());
        harness
            .emit_worker_line(serde_json::json!({
                "type": "result",
                "id": "req-a",
                "result": { "status": "completed" }
            }))
            .await;

        let received_a = tokio::time::timeout(Duration::from_secs(5), consumer_a)
            .await
            .expect("request A must complete without overflow once consumer drains")
            .unwrap();
        assert_eq!(received_a.len(), prefill + 25 * 18 + 1);
        assert_eq!(received_a, expected_a);
    }

    #[tokio::test]
    async fn stream_backpressure_handles_unknown_request_cancellation_and_worker_exit() {
        let mut harness = DuplexWorker::start().await;

        // Unknown request_id must fail immediately instead of hanging.
        harness
            .emit_worker_line(serde_json::json!({
                "type": "host_call",
                "id": "unknown:bp",
                "requestId": "missing-req",
                "method": "network.stream.backpressure",
                "params": {}
            }))
            .await;
        let unknown_reply = harness.read_host_message().await;
        assert_eq!(unknown_reply["type"], "host_error", "{unknown_reply}");
        assert_eq!(unknown_reply["id"], "unknown:bp");

        // Parked network.stream.backpressure must wake cleanly on receiver drop or cancel.
        let cancellation = CancellationToken::new();
        let (stream_a, cancel_a) = harness
            .register_request("req-a", cancellation.clone())
            .await;
        let fill = PLUGIN_EVENT_CHANNEL_CAPACITY - STREAM_BACKPRESSURE_MIN_AVAILABLE + 1;
        for index in 0..fill {
            harness
                .emit_worker_line(serde_json::json!({
                    "type": "event",
                    "id": "req-a",
                    "event": { "type": "text-delta", "text": format!("ev-{index}") }
                }))
                .await;
        }
        harness.wait_for_buffered("req-a", fill).await;

        harness
            .emit_worker_line(serde_json::json!({
                "type": "host_call",
                "id": "req-a:bp",
                "requestId": "req-a",
                "method": "network.stream.backpressure",
                "params": {}
            }))
            .await;
        harness
            .emit_worker_line(serde_json::json!({
                "type": "host_call",
                "id": "probe:bp",
                "requestId": "probe",
                "method": "network.stream.close",
                "params": { "streamId": "nonexistent" }
            }))
            .await;
        assert_eq!(harness.read_host_message().await["id"], "probe:bp");

        drop(stream_a);
        assert!(cancel_a.is_cancelled());
        assert!(!cancellation.is_cancelled());
        let mut saw_cancel = false;
        let mut saw_bp_error = false;
        for _ in 0..2 {
            let msg = harness.read_host_message().await;
            if msg["type"] == "cancel" && msg["id"] == "req-a" {
                saw_cancel = true;
            } else if msg["type"] == "host_error" && msg["id"] == "req-a:bp" {
                saw_bp_error = true;
            } else {
                panic!("unexpected host message: {msg}");
            }
        }
        assert!(saw_cancel && saw_bp_error);

        // Worker exit while a request is parked inside network.stream.backpressure must also
        // unblock and fail the pending request cleanly.
        let (mut stream_b, cancel_b) = harness
            .register_request("req-b", CancellationToken::new())
            .await;
        for index in 0..fill {
            harness
                .emit_worker_line(serde_json::json!({
                    "type": "event",
                    "id": "req-b",
                    "event": { "type": "text-delta", "text": format!("b-{index}") }
                }))
                .await;
        }
        harness.wait_for_buffered("req-b", fill).await;
        harness
            .emit_worker_line(serde_json::json!({
                "type": "host_call",
                "id": "req-b:bp",
                "requestId": "req-b",
                "method": "network.stream.backpressure",
                "params": {}
            }))
            .await;
        harness
            .emit_worker_line(serde_json::json!({
                "type": "host_call",
                "id": "probe:bp2",
                "requestId": "probe",
                "method": "network.stream.close",
                "params": { "streamId": "nonexistent" }
            }))
            .await;
        assert_eq!(harness.read_host_message().await["id"], "probe:bp2");

        let DuplexWorker {
            session,
            worker_stdout,
            mut worker_stdin,
            ..
        } = harness;
        drop(worker_stdout);

        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(5), worker_stdin.read_line(&mut line))
            .await
            .expect("parked stream.backpressure must reply with host_error on worker exit")
            .unwrap();
        assert!(read > 0);
        let bp_exit: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(bp_exit["type"], "host_error", "{bp_exit}");
        assert_eq!(bp_exit["id"], "req-b:bp");
        assert!(cancel_b.is_cancelled());
        assert!(session.host.invocations.lock().await.is_empty());

        let terminal = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let WorkerStreamItem::Result(result) = stream_b.recv().await.unwrap() {
                    return result;
                }
            }
        })
        .await
        .unwrap();
        assert!(matches!(
            terminal,
            Err(Error::Provider(ref msg)) if msg.contains("worker exited")
        ));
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
            let total_lines = PLUGIN_EVENT_CHANNEL_CAPACITY + 100;
            let producer = tokio::spawn(async move {
                for index in 0..total_lines {
                    if lines_tx.send(Ok(format!("line-{index}"))).await.is_err() {
                        break;
                    }
                }
            });
            harness
                .session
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
                assert!(
                    cancel_a.is_cancelled(),
                    "parent cancellation must synchronously cascade to child request token"
                );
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
            assert!(
                cancel_a.is_cancelled(),
                "dropping WorkerStream must synchronously cancel request token"
            );
            assert_eq!(
                cancellation.is_cancelled(),
                explicit_cancel,
                "dropping WorkerStream must not cancel the caller's parent token"
            );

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

            // Both streams and invocations maps must be completely cleaned up, releasing the producer.
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let streams_empty = harness.session.host.streams.lock().await.is_empty();
                    let invocations_empty =
                        harness.session.host.invocations.lock().await.is_empty();
                    if streams_empty && invocations_empty {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("host streams and invocations must clean up after slow consumer drop/cancel");
            tokio::time::timeout(Duration::from_secs(5), producer)
                .await
                .expect("upstream producer must exit once stream receiver is released")
                .unwrap();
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
        }
    }

    #[tokio::test]
    async fn worker_exit_clears_streams_and_invocations_and_fails_pending_requests() {
        let harness = DuplexWorker::start().await;
        let (mut stream_a, cancel_a) = harness
            .register_request("req-a", CancellationToken::new())
            .await;
        let (lines_tx, lines_rx) = mpsc::channel::<Result<String>>(16);
        harness
            .session
            .host
            .streams
            .lock()
            .await
            .insert("stream-a".into(), Arc::new(Mutex::new(lines_rx)));

        // Close worker stdout to simulate an abrupt worker crash/exit.
        let DuplexWorker {
            session,
            worker_stdout,
            ..
        } = harness;
        drop(worker_stdout);

        let item = tokio::time::timeout(Duration::from_secs(5), stream_a.recv())
            .await
            .expect("pending stream must fail promptly on worker exit")
            .expect("pending stream must yield a terminal Result");
        assert!(matches!(
            item,
            WorkerStreamItem::Result(Err(Error::Provider(ref msg))) if msg.contains("worker exited")
        ));
        assert!(session.exited.load(Ordering::Acquire));
        assert!(cancel_a.is_cancelled());
        assert!(session.host.streams.lock().await.is_empty());
        assert!(session.host.invocations.lock().await.is_empty());
        assert!(
            lines_tx.is_closed(),
            "cleared host stream must drop its receiver so upstream pumps exit"
        );
    }

    #[tokio::test]
    async fn old_session_exit_does_not_affect_new_session_state() {
        let old_worker = DuplexWorker::start().await;
        let (mut old_stream, old_cancel) = old_worker
            .register_request("req-old", CancellationToken::new())
            .await;
        let (old_lines_tx, old_lines_rx) = mpsc::channel::<Result<String>>(16);
        old_worker
            .session
            .host
            .streams
            .lock()
            .await
            .insert("stream-old".into(), Arc::new(Mutex::new(old_lines_rx)));

        // A freshly spawned worker session registers an active request and stream BEFORE
        // the old worker's stdout reader reaches EOF.
        let mut new_worker = DuplexWorker::start().await;
        let (mut new_stream, new_cancel) = new_worker
            .register_request("req-new", CancellationToken::new())
            .await;
        let (new_lines_tx, new_lines_rx) = mpsc::channel::<Result<String>>(16);
        new_lines_tx.send(Ok("fresh-line".into())).await.unwrap();
        new_worker
            .session
            .host
            .streams
            .lock()
            .await
            .insert("stream-new".into(), Arc::new(Mutex::new(new_lines_rx)));

        // Old worker stdout hits EOF, invoking fail_pending on the old session.
        let DuplexWorker {
            session: old_session,
            worker_stdout: old_stdout,
            ..
        } = old_worker;
        drop(old_stdout);

        let old_item = tokio::time::timeout(Duration::from_secs(5), old_stream.recv())
            .await
            .expect("old request must fail on old session exit")
            .expect("old request must yield Result");
        assert!(matches!(
            old_item,
            WorkerStreamItem::Result(Err(Error::Provider(ref msg))) if msg.contains("worker exited")
        ));
        assert!(old_session.exited.load(Ordering::Acquire));
        assert!(old_cancel.is_cancelled());
        assert!(old_session.pending.lock().await.is_empty());
        assert!(old_session.host.invocations.lock().await.is_empty());
        assert!(old_session.host.streams.lock().await.is_empty());
        assert!(old_lines_tx.is_closed());

        // Late registration on the exited old session must be rejected without leaking state.
        assert!(old_session
            .try_register("req-late", CancellationToken::new(), None)
            .await
            .is_err());
        assert!(old_session.pending.lock().await.is_empty());
        assert!(old_session.host.invocations.lock().await.is_empty());

        // New session's pending, invocations, and streams must remain completely untouched.
        assert!(!new_worker.session.exited.load(Ordering::Acquire));
        assert!(!new_cancel.is_cancelled());
        assert!(new_worker
            .session
            .pending
            .lock()
            .await
            .contains_key("req-new"));
        assert!(new_worker
            .session
            .host
            .invocations
            .lock()
            .await
            .contains_key("req-new"));
        assert!(new_worker
            .session
            .host
            .streams
            .lock()
            .await
            .contains_key("stream-new"));
        assert!(!new_lines_tx.is_closed());

        // New session continues serving stream.read, events, and completion normally.
        drop(new_lines_tx);
        new_worker
            .emit_worker_line(serde_json::json!({
                "type": "host_call",
                "id": "new:1",
                "requestId": "req-new",
                "method": "network.stream.read",
                "params": { "streamId": "stream-new" }
            }))
            .await;
        let reply = new_worker.read_host_message().await;
        assert_eq!(reply["type"], "host_result", "{reply}");
        assert_eq!(reply["result"]["lines"], serde_json::json!(["fresh-line"]));
        new_worker
            .emit_worker_line(serde_json::json!({
                "type": "event",
                "id": "req-new",
                "event": { "type": "text-delta", "text": "fresh-line" }
            }))
            .await;
        new_worker
            .emit_worker_line(serde_json::json!({
                "type": "result",
                "id": "req-new",
                "result": { "status": "completed" }
            }))
            .await;
        let event = tokio::time::timeout(Duration::from_secs(5), new_stream.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(event, WorkerStreamItem::Event(ref v) if v["text"] == "fresh-line"));
        let result = tokio::time::timeout(Duration::from_secs(5), new_stream.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(result, WorkerStreamItem::Result(Ok(ref v)) if v["status"] == "completed")
        );
    }
}
