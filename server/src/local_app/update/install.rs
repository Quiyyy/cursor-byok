//! Owns the close → official install → patch → launch sequence and interrupted recovery.
use super::super::NativeAgent;
use super::*;
impl CursorHarness {
    pub async fn install_cursor_update(&self, expected_id: &str) -> Result<Status> {
        let gate = self
            .inner
            .update
            .gate
            .clone()
            .try_lock_owned()
            .map_err(|_| Error::Busy("Cursor update task is already running".into()))?;
        let operation = self
            .inner
            .lifecycle
            .clone()
            .try_lock_owned()
            .map_err(|_| Error::Busy("Cursor takeover is changing".into()))?;
        self.inner.update.ensure_accepting()?;
        ensure_management_settings()?;
        if self.inner.update.pending() {
            return Err(Error::Busy(
                "Recover the interrupted Cursor update first".into(),
            ));
        }
        if !self.inner.store.cursor_update_settings().await?.enabled {
            return Err(Error::Config(
                "Enable Cursor update management before installing a managed update".into(),
            ));
        }
        if self.inner.store.cursor_takeover_enabled().await?
            && !matches!(self.inner.ca.state()?, crate::local_app::CaState::Ready)
        {
            return Err(Error::Config(
                "Trust the local CA before updating active Cursor takeover".into(),
            ));
        }
        let prepared = self
            .inner
            .update
            .progress
            .read()
            .prepared
            .clone()
            .ok_or_else(|| Error::Config("Check the Cursor update before installing".into()))?;
        let native = self.inner.native.staged()?;
        if prepared.candidate().id != expected_id
            || prepared.patch_revision != native.patch_revision()
        {
            return Err(Error::Config(
                "The checked Cursor update changed; check again".into(),
            ));
        }
        self.inner.update.phase(Phase::Verifying);
        self.inner.update.progress.write().error = None;
        let harness = self.clone();
        tokio::spawn(async move {
            let (_gate, _operation) = (gate, operation);
            let result = harness.perform_cursor_update(&native, prepared).await;
            harness.inner.update.finish(result);
        });
        self.cursor_update_status().await
    }
    async fn perform_cursor_update(&self, native: &NativeAgent, prepared: Prepared) -> Result<()> {
        prepared.validate()?;
        let runtime = &self.inner.update;
        let current = package::Product::read(self.inner.native.app_path())?;
        if semver::Version::parse(&prepared.check.version).unwrap()
            <= semver::Version::parse(&current.version).unwrap()
        {
            return Err(Error::Config(
                "Cursor is already at this version or newer".into(),
            ));
        }
        let installer = runtime.package_dir(&prepared.release).join("installer.exe");
        if package::checksum(&installer)? != prepared.sha256 {
            return Err(Error::Config(
                "Cursor installer changed after preflight".into(),
            ));
        }
        windows::verify(&runtime.root, &installer).await?;
        let executable =
            crate::local_app::native_agent::cursor_executable(self.inner.native.app_path())
                .canonicalize()?;
        runtime.phase(Phase::Closing);
        let launch = windows::close(&runtime.root, &executable).await?;
        let after_close = package::Product::read(self.inner.native.app_path())?;
        if after_close.version != current.version || after_close.commit != current.commit {
            return Err(Error::Config(
                "Cursor changed while closing; check the update again".into(),
            ));
        }
        let mut operation = Operation {
            phase: Phase::Installing,
            old_version: current.version,
            prepared,
            launch,
            installer_pid: None,
            installer_started_ms: chrono::Utc::now().timestamp_millis() - 1000,
        };
        self.run_cursor_installer(native, &mut operation, &installer, &executable)
            .await?;
        self.complete_cursor_update(&mut operation).await
    }

    async fn run_cursor_installer(
        &self,
        native: &NativeAgent,
        operation: &mut Operation,
        installer: &Path,
        executable: &Path,
    ) -> Result<()> {
        let runtime = &self.inner.update;
        operation.phase = Phase::Installing;
        operation.installer_pid = None;
        operation.installer_started_ms = chrono::Utc::now().timestamp_millis() - 1000;
        runtime.journal(operation)?;
        // The running service may be using the installed Node executable.
        // Release it only after closing the editor and recording recovery.
        self.service().stop().await?;
        self.inner.native.invalidate().await;
        runtime.phase(Phase::Installing);
        let log = runtime.root.join("installer.log");
        let mut child =
            windows::installer_command(installer, executable.parent().unwrap(), &log).spawn()?;
        operation.installer_pid = child.id();
        runtime.journal(operation)?;
        // Do not kill an official installer on client disconnect, app-window close or timeout.
        let status = tokio::time::timeout(std::time::Duration::from_secs(600),child.wait()).await
            .map_err(|_|Error::Config("Cursor installer is taking too long; it has not been terminated. Wait for it to finish, then recover takeover".into()))??;
        if !status.success() {
            return Err(Error::Config(format!(
                "Cursor installer failed ({status}); log: {}",
                log.display()
            )));
        }
        native.verify_originals(&operation.prepared.check)?;
        Ok(())
    }
    async fn complete_cursor_update(&self, operation: &mut Operation) -> Result<()> {
        let runtime = &self.inner.update;
        let executable =
            crate::local_app::native_agent::cursor_executable(self.inner.native.app_path())
                .canonicalize()?;
        if windows::running(&runtime.root, &executable).await? {
            return Err(Error::Config(
                "Cursor was opened during the update. Close it, then recover takeover".into(),
            ));
        }
        runtime.phase(Phase::Patching);
        operation.phase = Phase::Patching;
        runtime.journal(operation)?;
        let address = self
            .inner
            .backend_addr
            .read()
            .ok_or_else(|| Error::Config("BYOK server is not ready".into()))?;
        let takeover = self.inner.store.cursor_takeover_enabled().await?;
        if takeover {
            ensure_managed_installation(self.inner.native.app_path())?;
            let ready = async {
                self.restart_update_package().await?;
                self.inner.native.enable(address).await?;
                self.inner
                    .native
                    .verify_updated(&operation.prepared.check)
                    .await?;
                self.inner.native.verify_catalog().await?;
                self.enable_transport(address).await
            }
            .await;
            if let Err(error) = ready {
                // The pending journal keeps the installation backups for retry.
                if let Err(cleanup) = self.disable_inner().await {
                    tracing::warn!(%cleanup, "failed to clean up updated Cursor takeover");
                }
                return Err(error);
            }
        } else {
            self.service().stop().await?;
            self.inner.native.disable().await?;
            settings::clear_proxy_settings()?;
            self.inner.proxy.lock().await.stop().await;
        }
        runtime.phase(Phase::Starting);
        operation.phase = Phase::Starting;
        runtime.journal(operation)?;
        windows::launch(&executable, &operation.launch).await?;
        if takeover && !self.service().running() {
            return Err(Error::Config("Cursor service stopped during update".into()));
        }
        tokio::fs::remove_file(runtime.operation_path()).await?;
        let mut progress = runtime.progress.write();
        progress.phase = Phase::Complete;
        progress.prepared = None;
        progress.error = None;
        Ok(())
    }
    pub async fn recover_cursor_update(&self) -> Result<Status> {
        if !self.inner.update.pending() {
            return Err(Error::Config(
                "There is no interrupted Cursor update to recover".into(),
            ));
        }
        let gate = self
            .inner
            .update
            .gate
            .clone()
            .try_lock_owned()
            .map_err(|_| Error::Busy("Cursor update task is already running".into()))?;
        let operation = self
            .inner
            .lifecycle
            .clone()
            .try_lock_owned()
            .map_err(|_| Error::Busy("Cursor takeover is changing".into()))?;
        self.inner.update.ensure_accepting()?;
        self.inner.update.phase(Phase::Verifying);
        self.inner.update.progress.write().error = None;
        let harness = self.clone();
        tokio::spawn(async move {
            let (_gate, _operation) = (gate, operation);
            let result = harness.recover_cursor_update_locked(true).await;
            harness.inner.update.finish(result);
        });
        self.cursor_update_status().await
    }
    pub(in crate::local_app) async fn recover_cursor_update_locked(
        &self,
        retry_install: bool,
    ) -> Result<()> {
        let runtime = &self.inner.update;
        let Some(mut operation) = runtime.operation()? else {
            return Ok(());
        };
        let installer = runtime
            .package_dir(&operation.prepared.release)
            .join("installer.exe");
        {
            if windows::installer_running(
                &runtime.root,
                &installer,
                operation.installer_pid.unwrap_or(0),
                operation.installer_started_ms,
            )
            .await?
            {
                return Err(Error::Busy(
                    "The previous Cursor installer is still running; wait and recover again".into(),
                ));
            }
        }
        let current = package::Product::read(self.inner.native.app_path())?;
        if current.version != operation.prepared.check.version
            && current.version != operation.old_version
        {
            return Err(Error::Config("Cursor version changed outside the interrupted update; inspect the installation before retrying".into()));
        }
        let needs_install = current.version == operation.old_version;
        if needs_install && !retry_install {
            return Err(Error::Config("The interrupted Cursor installation has not completed; confirm recovery to retry the checked installer".into()));
        }
        if !needs_install && current.commit != operation.prepared.check.commit {
            return Err(Error::Config(
                "Cursor build changed outside the interrupted update".into(),
            ));
        }
        if needs_install {
            ensure_management_settings()?;
        }
        let native = self.inner.native.staged()?;
        let revision = native.patch_revision();
        let needs_preflight = operation.prepared.patch_revision != revision;
        if needs_install || needs_preflight {
            let checksum = package::checksum(&installer).map_err(|error| {
                Error::Config(format!(
                    "Cannot read the checked Cursor installer for recovery: {error}"
                ))
            })?;
            if checksum != operation.prepared.sha256 {
                return Err(Error::Config(
                    "Cursor installer changed after preflight".into(),
                ));
            }
            windows::verify(&runtime.root, &installer).await?;
        }
        if needs_preflight {
            let check = self
                .preflight_signed_package(
                    &native,
                    &installer,
                    &operation.prepared.release,
                    CancellationToken::new(),
                )
                .await?;
            if check.version != operation.prepared.check.version
                || check.commit != operation.prepared.check.commit
            {
                return Err(Error::Config(
                    "Cursor build in the checked installer differs from the interrupted update"
                        .into(),
                ));
            }
            let installed = package::Product::read(self.inner.native.app_path())?;
            if installed.version != current.version || installed.commit != current.commit {
                return Err(Error::Config(
                    "Cursor changed during recovery preflight; retry recovery".into(),
                ));
            }
            operation.prepared.check = check;
            operation.prepared.patch_revision = revision;
            runtime.journal(&operation)?;
        }
        // Recovery can span BYOK upgrades. All prerequisites above must succeed
        // before closing Cursor or retrying the irreversible installation step.
        if retry_install {
            let executable =
                crate::local_app::native_agent::cursor_executable(self.inner.native.app_path())
                    .canonicalize()?;
            if windows::running(&runtime.root, &executable).await? {
                operation.launch = windows::close(&runtime.root, &executable).await?;
            }
            if needs_install {
                self.run_cursor_installer(&native, &mut operation, &installer, &executable)
                    .await?;
            }
        }
        self.complete_cursor_update(&mut operation).await
    }
}
